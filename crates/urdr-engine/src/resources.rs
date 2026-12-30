//! Databases, collections and documents, stored on disk.
//!
//! Each database is a directory of its own under the engine's root, with
//! its own log (decision 38), named as [`names::directory`] says (decision
//! 39). Inside it, the catalog (P1-13) holds the collections and documents
//! and the node store (P1-12) holds the XML, all in transactions (P1-10).
//! Every operation here is one transaction, committed before it returns.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};

use urdr_catalog::{CatalogError, CollectionSettings, DocumentKind, STREAM_MIN_BYTES};
use urdr_index::{IndexError, RangeIndexDef};
use urdr_io::PoolFs;
use urdr_nodestore::{NodeStoreError, ParsedDocument, StoredDocument};
use urdr_security::access::{AccessControl, AccessError, Action, Grant, Privilege};
use urdr_security::sandbox::Sandbox;
use urdr_storage_api::PAGE_SIZE;
use urdr_txn::{Txn, TxnError};
use urdr_xdm::AtomicValue;
use urdr_xml_parse::XmlError;
use urdr_xq_plan::{
    Op, OpKind, RangeBound, RangeIndexSpec, VarName, fulltext_candidates, operand_fits,
    use_fulltext_indexes, use_range_indexes,
};

use crate::available::{self, Available};
use crate::disk_reserve::{DiskReserve, on_disk};
use crate::error::{EngineError, ErrorCode};
use crate::folder_lock::FolderLock;
use crate::keys;
use crate::names;
use crate::txns::{Scope, in_scope};
use crate::worker::{Ctx, LocalFuture, Open, Worker};

/// What [`crate::Session::store_document`] does when the document exists
/// or not.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StoreMode {
    /// Fail with `urdr:RES0002` if the document exists.
    Create,
    /// Fail with `urdr:RES0001` if the document does not exist.
    Replace,
    /// Create the document, or replace it.
    #[default]
    Upsert,
}

/// Whether a stored resource is an XML document or a binary resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    /// An XML document.
    Xml,
    /// A binary resource: bytes kept as stored (architecture invariant 7).
    Binary,
}

/// A document or binary resource in a collection, as
/// [`crate::Session::list`] gives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceInfo {
    /// Its name in the collection.
    pub name: String,
    /// XML or binary.
    pub kind: ResourceKind,
    /// Size in bytes: as stored for XML, the content for binary.
    pub size: u64,
    /// When it was first stored, in microseconds since the Unix epoch.
    pub created: i64,
    /// When its content or name last changed, likewise.
    pub changed: i64,
    /// Its version: changes whenever its content is stored again.
    pub version: Version,
}

/// The version of a stored document or binary resource, for saving only
/// if nobody changed it since it was read (optimistic concurrency,
/// decision `conditional-store`).
///
/// A version is an opaque token. Compare two for equality only: their
/// order and form mean nothing, and may change between releases. Every
/// store gives the document a new version, never one it or any other
/// document of the database had before, so a document deleted and stored
/// again does not get its old version back. A rename keeps the version.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Version(String);

impl Version {
    /// A version from its token, as [`Version::as_str`] gave it. Any text
    /// is accepted: one that is no document's version never matches.
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    /// The version the catalog numbers `version`
    /// ([`urdr_catalog::DocumentInfo::version`]): every stored content
    /// gets a new number, never reused within the database.
    pub(crate) fn of(version: u64) -> Self {
        Self(format!("{version:x}"))
    }

    /// The token, as clients send it back.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// `urdr:RES0004` unless `current`, the version of the document at
/// `path` (`None` if there is none), is `expected`.
fn check_version(
    path: &str,
    current: Option<u64>,
    expected: Option<&Version>,
) -> Result<(), EngineError> {
    let Some(expected) = expected else {
        return Ok(());
    };
    match current.map(Version::of) {
        Some(v) if v == *expected => Ok(()),
        Some(v) => Err(EngineError::new(
            ErrorCode::RES0004,
            format!(
                "document {path} changed since version {expected} was read: it is now version {v}"
            ),
        )),
        None => Err(EngineError::new(
            ErrorCode::RES0004,
            format!("document {path} was expected at version {expected} but does not exist"),
        )),
    }
}

/// What [`Resources::resource`] found.
pub(crate) enum Found {
    Xml(Arc<StoredDocument>),
    Binary(Vec<u8>),
}

/// Threads of the I/O pool shared by all databases.
pub(crate) const IO_THREADS: usize = 8;

/// Directories being created or dropped start with this, which
/// [`names::directory`] never produces.
pub(crate) const TEMP_PREFIX: &str = "~";

/// The values of a range bound, if each is a literal or a supplied
/// variable that compares like its key field (decision 56).
pub(crate) fn bound_values(
    bound: &RangeBound,
    spec: &RangeIndexSpec,
    values: &HashMap<VarName, AtomicValue>,
) -> Option<Vec<AtomicValue>> {
    bound
        .values()
        .iter()
        .zip(&spec.fields)
        .map(|(op, field)| {
            let v = match &op.kind {
                OpKind::Literal(v) => v.clone(),
                OpKind::Variable { name, .. } => values.get(name)?.clone(),
                _ => return None,
            };
            operand_fits(field.kind, v.type_annotation()).then_some(v)
        })
        .collect()
}

/// Copies every file of directory `from` into the empty directory `to`,
/// and makes the copies durable. Subdirectories are not copied.
pub(crate) fn copy_files(from: &Path, to: &Path) -> Result<(), EngineError> {
    let entries = fs::read_dir(from).map_err(|e| io_error("read", from, &e))?;
    for entry in entries {
        let entry = entry.map_err(|e| io_error("read", from, &e))?;
        if !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        let target = to.join(entry.file_name());
        fs::copy(entry.path(), &target).map_err(|e| io_error("copy", &entry.path(), &e))?;
        // Windows flushes only a handle opened for writing.
        fs::OpenOptions::new()
            .write(true)
            .open(&target)
            .and_then(|f| f.sync_all())
            .map_err(|e| io_error("sync", &target, &e))?;
    }
    Ok(())
}

pub(crate) fn std_bound<'a>(
    bound: &RangeBound,
    values: &'a [AtomicValue],
) -> Bound<&'a [AtomicValue]> {
    match bound {
        RangeBound::Unbounded => Bound::Unbounded,
        RangeBound::Included(_) => Bound::Included(values),
        RangeBound::Excluded(_) => Bound::Excluded(values),
    }
}

/// The threads all queries together may start beside their own when the
/// host set no number: as many as the machine has cores, so that the
/// loops of all queries never ask for more than the machine runs at
/// once. One where the machine cannot say.
pub(crate) fn default_helper_threads() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
}

#[derive(Debug)]
pub(crate) struct Resources {
    root: PathBuf,
    pub(crate) fs: PoolFs,
    /// Where backups go (decision `database-backup`); set once by
    /// `Engine::with_backups`.
    pub(crate) backups: OnceLock<PathBuf>,
    /// Users, roles and grants: checked before every operation on data
    /// (architecture invariant 14).
    access: Arc<AccessControl>,
    /// The databases, open or not. Every request takes the lock to find its database,
    /// so it is held only to look one up, add one or take one out, never
    /// while files are copied or a database opens or closes.
    databases: Mutex<BTreeMap<String, Entry>>,
    /// The names of databases being created, restored or dropped, which
    /// nobody else may use for a new one meanwhile ([`Reserved`]). Taken
    /// after `databases` where both are held.
    changing: Mutex<BTreeSet<String>>,
    /// Held while a database is opened again, and when it was last tried
    /// ([`crate::reopen`]). Taken before `databases` where both are held.
    pub(crate) reopening: Mutex<HashMap<String, std::time::Instant>>,
    /// The free disk space work that adds data leaves.
    pub(crate) disk: Arc<DiskReserve>,
    /// Most pages each database keeps in memory.
    pub(crate) cache_pages: usize,
    /// The documents the last requests read, kept as trees (decision
    /// `document-cache`).
    pub(crate) documents: Arc<crate::doc_cache::DocCache>,
    /// Compiled XSLT stylesheets, known by their content (work package
    /// X-03, decision `stylesheet-cache`).
    pub(crate) stylesheets: urdr_xslt::StylesheetCache,
    /// Compiled query plans, known by their text ([`crate::plans`]).
    pub(crate) plans: crate::plans::PlanCache,
    /// Lets one check of a database's indexes run at a time
    /// ([`crate::check`]).
    pub(crate) checking: crate::slots::Slots,
    /// Threads an index build uses; 0 for the default.
    build_threads: usize,
    /// What queries may reach outside the database (architecture
    /// invariant 15); set by `Engine::with_sandbox`.
    sandbox: RwLock<Arc<Sandbox>>,
    /// The folders and hosts administrators open while the server runs.
    pub(crate) openings: crate::openings::Openings,
    /// The limit administrators set while the server runs.
    pub(crate) kept_limits: crate::kept_limits::KeptLimits,
    /// TLS for queries' `https:` fetches; set by `Engine::with_schema_sites`.
    tls: RwLock<Option<Arc<dyn crate::fetch::SchemaTls>>>,
    /// The threads all queries and transformations together may start
    /// beside their own (decision `query-cores`); set by
    /// `Engine::with_query_helper_threads`. With it, how many there are
    /// in all.
    helpers: RwLock<(usize, Arc<urdr_xq_exec::SharedCores>)>,
    /// The memory all queries and transformations together may hold
    /// (decision `query-memory-budget`); set by
    /// `Engine::with_query_memory_budget`. `None` for no such limit.
    budget: RwLock<Option<Arc<urdr_xq_exec::MemoryBudget>>>,
    /// Keeps other engines out of `root`. The last field, so that it is
    /// dropped after `databases`, whose threads close their files then.
    _lock: FolderLock,
}

/// A database under the engine's root.
#[derive(Debug, Clone)]
pub(crate) enum Entry {
    Open(Arc<Worker>),
    /// It could not be opened, for this reason. The others are open; this
    /// one keeps its name and its files, and a request for it tries again
    /// now and then ([`crate::reopen`]).
    Unavailable(EngineError),
}

/// What a client is told about a database that could not be opened. The
/// reason names files of the server, so only the server's log has it.
pub(crate) fn unavailable(name: &str) -> EngineError {
    storage_error(format!(
        "database {name} is unavailable: it could not be opened. The server's log says why"
    ))
}

/// A name in [`Resources::changing`], free again when dropped.
struct Reserved<'a> {
    names: &'a Mutex<BTreeSet<String>>,
    name: String,
}

impl Drop for Reserved<'_> {
    fn drop(&mut self) {
        self.names
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.name);
    }
}

/// The paths of every collection of the database, as one snapshot shows
/// them.
async fn collection_names(ctx: &Ctx, scope: Scope, user: &str) -> Result<Vec<String>, EngineError> {
    let snapshot = crate::txns::snapshot(ctx, scope, user)?;
    let all = ctx.catalog.collections(&snapshot).await;
    Ok(all
        .map_err(catalog_error)?
        .into_iter()
        .map(|c| c.name)
        .collect())
}

/// The collections of `all`, of `database`, that `user` may read, in path
/// order; `urdr:PERM0001` if there are none and the user may not manage
/// the database ([`Resources::collections`]).
fn readable(
    access: &AccessControl,
    user: &str,
    database: &str,
    all: Vec<String>,
) -> Result<Vec<String>, EngineError> {
    let mut out: Vec<String> = all
        .into_iter()
        .filter(|c| {
            access.allowed(
                user,
                &Action::Read {
                    database,
                    collection: c,
                },
            )
        })
        .collect();
    if out.is_empty() && !access.allowed(user, &Action::DropDatabase(database)) {
        access
            .check(user, &Action::DropDatabase(database))
            .map_err(access_error)?;
    }
    out.sort();
    Ok(out)
}

pub(crate) fn not_found(what: &str, name: &str) -> EngineError {
    EngineError::new(ErrorCode::RES0001, format!("{what} {name:?} not found"))
}

/// Why an XML document could not be read: missing, or a binary resource.
pub(crate) async fn not_xml(
    ctx: &Ctx,
    snapshot: &urdr_txn::Snapshot,
    collection: &str,
    name: &str,
    path: &str,
) -> EngineError {
    match ctx.catalog.document(snapshot, collection, name).await {
        Ok(Some(d)) if d.kind == DocumentKind::Binary => EngineError::new(
            ErrorCode::RES0001,
            format!("{path:?} is a binary resource, not an XML document"),
        ),
        Ok(_) => not_found("document", path),
        Err(e) => catalog_error(e),
    }
}

pub(crate) fn exists(what: &str, name: &str) -> EngineError {
    EngineError::new(
        ErrorCode::RES0002,
        format!("{what} {name:?} already exists"),
    )
}

/// `urdr:STOR0001`: the storage below failed.
/// Fetches the first chunks of the XML document `doc`, called `path`, as stored. Runs on the database's thread;
/// [`decoded_xml`] makes the document of them on the caller's.
pub(crate) async fn fetch_xml(
    ctx: &Ctx,
    snapshot: urdr_txn::Snapshot,
    scope: Scope,
    doc: &urdr_catalog::DocumentInfo,
    path: String,
) -> Result<crate::doc_reads::Batch, EngineError> {
    let want = crate::doc_reads::Want {
        id: doc.id,
        version: doc.version,
        name: path,
        part: None,
    };
    crate::doc_reads::start(ctx, snapshot, scope, vec![want]).await
}

/// The document [`fetch_xml`] began to fetch, with document URI `uri`:
/// decodes its chunks and fetches the rest, on the caller's thread.
pub(crate) fn decoded_xml(
    worker: &Worker,
    first: crate::doc_reads::Batch,
    uri: String,
) -> Result<Arc<StoredDocument>, EngineError> {
    decoded(worker, first, uri).map(Arc::new)
}

/// [`decoded_xml`] before the document is shared, for a caller that
/// gives it its place among the trees of a query
/// ([`StoredDocument::at`]).
pub(crate) fn decoded(
    worker: &Worker,
    first: crate::doc_reads::Batch,
    uri: String,
) -> Result<StoredDocument, EngineError> {
    let doc = crate::doc_reads::finish(worker, first)?
        .pop()
        .ok_or_else(|| storage_error("a document was fetched without its chunks"))?;
    Ok(doc.with_document_uri(uri))
}

pub(crate) fn storage_error(message: impl Into<String>) -> EngineError {
    EngineError::new(ErrorCode::STOR0001, message)
}

pub(crate) fn io_error(what: &str, path: &Path, e: &std::io::Error) -> EngineError {
    storage_error(format!("cannot {what} {}: {e}", path.display()))
}

pub(crate) fn catalog_error(e: CatalogError) -> EngineError {
    match e {
        CatalogError::NotFound(what) => {
            EngineError::new(ErrorCode::RES0001, format!("{what} not found"))
        }
        CatalogError::Exists(what) => {
            EngineError::new(ErrorCode::RES0002, format!("{what} already exists"))
        }
        CatalogError::InvalidName(name) => {
            EngineError::new(ErrorCode::RES0003, format!("invalid name {name:?}"))
        }
        CatalogError::Store(NodeStoreError::Xml(e)) => xml_error(&e),
        CatalogError::Txn(TxnError::WriteConflict)
        | CatalogError::Store(NodeStoreError::Txn(TxnError::WriteConflict))
        | CatalogError::Index(IndexError::Txn(TxnError::WriteConflict)) => write_conflict(),
        CatalogError::Index(e @ (IndexError::Definition(_) | IndexError::Evaluation(_))) => {
            EngineError::new(ErrorCode::INDX0001, e.to_string())
        }
        e => storage_error(e.to_string()),
    }
}

/// A document that is not well-formed XML.
pub(crate) fn xml_error(e: &XmlError) -> EngineError {
    EngineError::new(
        ErrorCode::DOC0001,
        format!("{} (at byte {})", e.message(), e.offset()),
    )
}

/// `urdr:TXN0001`: `what` changed after an update query read it.
fn conflict(what: &str) -> EngineError {
    EngineError::new(
        ErrorCode::TXN0001,
        format!(
            "{what} was changed by someone else after the update read it; nothing was \
             changed, and the update can be run again"
        ),
    )
}

/// What [`Resources::store`] stores: an XML document's parser events, or
/// the error parsing it gave, or a binary resource's bytes.
enum Content {
    /// Parsed into records on the caller's thread; the text is freed then.
    Xml(Result<ParsedDocument, NodeStoreError>),
    /// A document over `STREAM_MIN_BYTES`, parsed and stored a batch at a
    /// time on the database's thread, so its records are never all in
    /// memory. A parse error then comes after the store began to write.
    LargeXml(Vec<u8>),
    Binary(Vec<u8>),
}

/// Maps a security error to its code.
pub(crate) fn access_error(e: AccessError) -> EngineError {
    let code = match &e {
        AccessError::Denied(_) => ErrorCode::PERM0001,
        AccessError::NotFound(_) => ErrorCode::RES0001,
        AccessError::Exists(_) => ErrorCode::RES0002,
        AccessError::Invalid(_) => ErrorCode::RES0003,
        AccessError::Storage(_) => ErrorCode::STOR0001,
    };
    EngineError::new(code, e.to_string())
}

pub(crate) fn txn_error(e: TxnError) -> EngineError {
    match e {
        TxnError::WriteConflict => write_conflict(),
        e => storage_error(e.to_string()),
    }
}

/// `urdr:TXN0001` for a record another open transaction holds (U-05).
fn write_conflict() -> EngineError {
    EngineError::new(
        ErrorCode::TXN0001,
        "write conflict: another transaction that has not ended changed the same data; \
         nothing was changed, and the change can be made again once it has ended",
    )
}

/// The parent collection of a path, if it has one.
fn parent<'a>(segments: &[&'a str], path: &'a str) -> Option<&'a str> {
    match segments.len() {
        0 | 1 => None,
        _ => {
            let last = segments.last().map_or(0, |s| s.len());
            Some(&path[..path.len() - last - 1])
        }
    }
}

/// Splits a document path into its collection and its name.
pub(crate) fn split_document(path: &str) -> Result<(String, String), EngineError> {
    let segments = names::path("document", path)?;
    let collection = parent(&segments, path).ok_or_else(|| {
        EngineError::new(
            ErrorCode::RES0003,
            format!("document path {path:?} names no collection"),
        )
    })?;
    let name = &path[collection.len() + 1..];
    Ok((collection.to_owned(), name.to_owned()))
}

/// Runs `body` in a new transaction and commits it; aborts it on error.
pub(crate) async fn in_txn<'a, T>(
    ctx: &'a Ctx,
    body: impl AsyncFnOnce(&Txn<PoolFs>) -> Result<T, EngineError>,
) -> Result<T, EngineError> {
    let txn = ctx.db.begin().await.map_err(txn_error)?;
    match body(&txn).await {
        Ok(v) => {
            txn.commit().await.map_err(txn_error)?;
            Ok(v)
        }
        Err(e) => {
            // The error the caller sees is the one that made us abort; a
            // failed abort is retried at the next begin.
            let _ = txn.abort().await;
            Err(e)
        }
    }
}

/// Pages of [`PAGE_SIZE`] bytes in `bytes`, at least
/// [`MIN_CACHE_PAGES`].
pub(crate) fn cache_pages(bytes: u64) -> usize {
    usize::try_from(bytes / PAGE_SIZE as u64)
        .unwrap_or(usize::MAX)
        .max(MIN_CACHE_PAGES)
}

/// The fewest pages a database's cache holds, whatever is asked: a B+tree
/// operation keeps a path of pages fixed, and a split a few more.
pub(crate) const MIN_CACHE_PAGES: usize = 64;

impl Resources {
    /// Opens every database under `root`, creating `root` if needed.
    /// Each database keeps at most `options.cache_bytes` of pages in
    /// memory.
    pub(crate) fn open(
        root: &Path,
        access: Arc<AccessControl>,
        options: &crate::OpenOptions,
    ) -> Result<Self, EngineError> {
        let cache_pages = cache_pages(options.cache_bytes);
        let build_threads = options.index_build_threads;
        let disk = Arc::new(DiskReserve::new(options.disk_reserve_bytes));
        fs::create_dir_all(root).map_err(|e| io_error("create", root, &e))?;
        // Before anything in the folder is opened or removed.
        let lock = FolderLock::take(root)?;
        let fs = PoolFs::new(IO_THREADS)
            .map_err(|e| storage_error(format!("cannot start the I/O pool: {e}")))?;
        let mut databases = BTreeMap::new();
        let mut tried = HashMap::new();
        let entries = fs::read_dir(root).map_err(|e| io_error("read", root, &e))?;
        for entry in entries {
            let entry = entry.map_err(|e| io_error("read", root, &e))?;
            let dir = entry.path();
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let Some(file_name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if file_name.starts_with(TEMP_PREFIX) {
                // Left over from a create or drop that did not finish.
                fs::remove_dir_all(&dir).map_err(|e| io_error("remove", &dir, &e))?;
                continue;
            }
            let Some(name) = names::from_directory(&file_name) else {
                continue;
            };
            // One damaged database, or one whose disk is full, must not
            // keep the others from being used. A database that needs an
            // upgrade does stop the start: it is whole, and what to do is
            // up to the administrator.
            let entry =
                match Worker::start(&fs, &dir, Open::Existing, cache_pages, build_threads, &disk) {
                    Ok(worker) => Entry::Open(Arc::new(worker)),
                    Err(e) if e.code == ErrorCode::STOR0002 => return Err(e),
                    Err(e) => {
                        tried.insert(name.clone(), std::time::Instant::now());
                        Entry::Unavailable(e)
                    }
                };
            databases.insert(name, entry);
        }
        Ok(Self {
            root: root.to_path_buf(),
            fs,
            backups: OnceLock::new(),
            access,
            databases: Mutex::new(databases),
            changing: Mutex::default(),
            reopening: Mutex::new(tried),
            disk,
            cache_pages,
            documents: Arc::new(crate::doc_cache::DocCache::new(
                options.document_cache_bytes,
            )),
            stylesheets: urdr_xslt::StylesheetCache::default(),
            plans: crate::plans::PlanCache::default(),
            checking: crate::slots::Slots::new(1),
            build_threads,
            sandbox: RwLock::new(Arc::new(Sandbox::deny_all())),
            openings: crate::openings::Openings::default(),
            kept_limits: crate::kept_limits::KeptLimits::load(root),
            tls: RwLock::new(None),
            helpers: RwLock::new((
                default_helper_threads(),
                urdr_xq_exec::SharedCores::new(default_helper_threads()),
            )),
            budget: RwLock::new(None),
            _lock: lock,
        })
    }

    /// The count of threads the loops of all queries share.
    pub(crate) fn helpers(&self) -> Arc<urdr_xq_exec::SharedCores> {
        Arc::clone(&self.helpers.read().unwrap_or_else(|e| e.into_inner()).1)
    }

    /// How many threads all queries together may start beside their own.
    pub(crate) fn helper_threads(&self) -> usize {
        self.helpers.read().unwrap_or_else(|e| e.into_inner()).0
    }

    /// Lets all queries together start `threads` threads beside their
    /// own. Queries that run now keep the count they started with.
    pub(crate) fn set_helpers(&self, threads: usize) {
        *self.helpers.write().unwrap_or_else(|e| e.into_inner()) =
            (threads, urdr_xq_exec::SharedCores::new(threads));
    }

    /// The memory all queries share, if it is limited.
    pub(crate) fn budget(&self) -> Option<Arc<urdr_xq_exec::MemoryBudget>> {
        self.budget
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Lets all queries together hold `bytes` at most; `None` for no
    /// such limit. Queries that run now keep the budget they started
    /// with.
    pub(crate) fn set_budget(&self, bytes: Option<usize>) {
        *self.budget.write().unwrap_or_else(|e| e.into_inner()) =
            bytes.map(urdr_xq_exec::MemoryBudget::new);
    }

    /// A stop signal for a query or transformation: it fires when
    /// `deadline` passes, when `cancel` is set, when the query holds
    /// more than `memory` bytes, or when the queries that run hold all of
    /// the budget they share.
    pub(crate) fn interrupt(
        &self,
        deadline: Option<std::time::Instant>,
        cancel: Option<Arc<std::sync::atomic::AtomicBool>>,
        memory: Option<usize>,
    ) -> urdr_xq_exec::Interrupt {
        urdr_xq_exec::Interrupt::with_limits(deadline, cancel, memory, self.budget())
    }

    /// What queries may reach outside the database.
    pub(crate) fn sandbox(&self) -> Arc<Sandbox> {
        Arc::clone(&self.sandbox.read().unwrap_or_else(|e| e.into_inner()))
    }

    /// Sets the TLS queries fetch `https:` addresses over.
    pub(crate) fn set_tls(&self, tls: Arc<dyn crate::fetch::SchemaTls>) {
        *self.tls.write().unwrap_or_else(|e| e.into_inner()) = Some(tls);
    }

    fn tls(&self) -> Option<Arc<dyn crate::fetch::SchemaTls>> {
        self.tls.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Puts `sandbox` in place of what queries may reach.
    pub(crate) fn set_sandbox(&self, sandbox: Sandbox) {
        *self.sandbox.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(sandbox);
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, BTreeMap<String, Entry>> {
        // A poisoned lock only means another thread panicked while holding
        // it; the map is changed in single steps.
        self.databases.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn worker(&self, name: &str) -> Result<Arc<Worker>, EngineError> {
        names::database(name)?;
        match self.lock().get(name) {
            Some(Entry::Open(worker)) if worker.failure().is_none() => {
                return Ok(Arc::clone(worker));
            }
            Some(_) => {}
            None => return Err(not_found("database", name)),
        }
        self.reopen(name)
    }

    /// The databases that could not be opened, and why.
    pub(crate) fn unavailable(&self) -> Vec<(String, EngineError)> {
        self.lock()
            .iter()
            .filter_map(|(name, entry)| match entry {
                Entry::Open(_) => None,
                Entry::Unavailable(e) => Some((name.clone(), e.clone())),
            })
            .collect()
    }

    /// Every database, and whether it takes changes.
    pub(crate) fn writable(&self) -> Vec<(String, bool)> {
        self.lock()
            .iter()
            .map(|(name, entry)| {
                let writable = matches!(entry, Entry::Open(w) if w.failure().is_none());
                (name.clone(), writable)
            })
            .collect()
    }

    /// Runs `f` on the thread of database `name`.
    pub(crate) fn call<T, F>(&self, database: &str, f: F) -> Result<T, EngineError>
    where
        T: Send + 'static,
        F: for<'a> FnOnce(&'a Ctx) -> LocalFuture<'a, Result<T, EngineError>> + Send + 'static,
    {
        self.worker(database)?.call(f)
    }

    /// `urdr:PERM0001` unless `user` may do `action`.
    pub(crate) fn check(&self, user: &str, action: &Action<'_>) -> Result<(), EngineError> {
        self.access.check(user, action).map_err(access_error)
    }

    /// The folder holding the databases.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// The users, roles and grants.
    pub(crate) fn access(&self) -> &AccessControl {
        &self.access
    }

    pub(crate) fn create_database(&self, user: &str, name: &str) -> Result<(), EngineError> {
        names::directory(name)?;
        self.check(user, &Action::CreateDatabase)?;
        self.disk.check(&self.root, 0)?;
        self.create_database_with(user, name, |dir, id| {
            self.start(dir, Open::Create(id)).map(drop)
        })
    }

    /// Starts the thread of the database in `dir`.
    pub(crate) fn start(&self, dir: &Path, open: Open) -> Result<Worker, EngineError> {
        Worker::start(
            &self.fs,
            dir,
            open,
            self.cache_pages,
            self.build_threads,
            &self.disk,
        )
    }

    /// Keeps `name` for a new database until the result is dropped.
    ///
    /// # Errors
    /// `urdr:RES0002` if there is a database of that name, or one is being
    /// created, restored or dropped.
    fn reserve(&self, name: &str) -> Result<Reserved<'_>, EngineError> {
        let dbs = self.lock();
        let mut changing = self.changing.lock().unwrap_or_else(|e| e.into_inner());
        if dbs.contains_key(name) || !changing.insert(name.to_owned()) {
            return Err(exists("database", name));
        }
        Ok(Reserved {
            names: &self.changing,
            name: name.to_owned(),
        })
    }

    /// Creates database `name` and gives `user` `manage` on it. `build`
    /// makes its files in the empty directory it is given, with the
    /// random ID a new database takes, and closes them again. That may
    /// take long, as when a backup is copied; only the name is kept
    /// meanwhile, and every other database goes on. The caller checks
    /// that `user` may.
    pub(crate) fn create_database_with(
        &self,
        user: &str,
        name: &str,
        build: impl FnOnce(&Path, [u8; 16]) -> Result<(), EngineError>,
    ) -> Result<(), EngineError> {
        let dir_name = names::directory(name)?;
        // Given back only after the database is in the map, or gone.
        let _reserved = self.reserve(name)?;
        // Built under a temporary name and renamed when complete, so a
        // crash never leaves a half-made database behind.
        let mut id = [0u8; 16];
        getrandom::fill(&mut id)
            .map_err(|e| storage_error(format!("no random database id: {e}")))?;
        let temp = self.root.join(format!(
            "{TEMP_PREFIX}creating-{}",
            id.iter().map(|b| format!("{b:02x}")).collect::<String>()
        ));
        let dir = self.root.join(&dir_name);
        fs::create_dir(&temp).map_err(|e| io_error("create", &temp, &e))?;
        let built = build(&temp, id);
        // The root is synced after the rename: without it a power cut
        // could take the new name back, and the next start would remove
        // the database, with every write acknowledged in it since.
        let renamed =
            built.and_then(|()| fs::rename(&temp, &dir).map_err(|e| io_error("rename", &temp, &e)));
        if let Err(e) = renamed {
            let _ = fs::remove_dir_all(&temp);
            return Err(e);
        }
        // Without syncing the root, a power cut could take the new name
        // back, and the next start would remove the database with every
        // write acknowledged in it since.
        if let Err(e) = crate::backup::sync_dir(&self.root) {
            if fs::rename(&dir, &temp).is_ok() {
                let _ = fs::remove_dir_all(&temp);
            }
            return Err(e);
        }
        let worker = self.start(&dir, Open::Existing)?;
        // The creator may manage what they created (decision 49). Granted
        // after the database exists, so a crash in between leaves a
        // database nobody but an administrator can use, never a grant on
        // a database someone else creates later. If the grant cannot be
        // saved, the new, empty database is removed again.
        let action = Action::DropDatabase(name);
        if !self.access.allowed(user, &action) {
            let grant = Grant::Database {
                database: name.to_owned(),
                privilege: Privilege::Manage,
            };
            if let Err(e) = self.access.grant_user(user, grant) {
                worker.stop();
                // Back under the temporary name first, so a crash
                // mid-way leaves only what the next start removes.
                if fs::rename(&dir, &temp).is_ok() {
                    let _ = fs::remove_dir_all(&temp);
                }
                return Err(access_error(e));
            }
        }
        self.lock()
            .insert(name.to_owned(), Entry::Open(Arc::new(worker)));
        Ok(())
    }

    /// Ends the backups and compactions of every database.
    pub(crate) fn end_copies(&self) {
        for entry in self.lock().values() {
            if let Entry::Open(worker) = entry {
                worker.end_copies();
            }
        }
    }

    pub(crate) fn drop_database(&self, user: &str, name: &str) -> Result<(), EngineError> {
        names::database(name)?;
        self.check(user, &Action::DropDatabase(name))?;
        // Its name is kept until its directory is gone, so that a new
        // database of that name does not meet it.
        let (entry, _reserved) = {
            // Not while it is being opened again, which would put it back.
            let mut tried = self.reopening.lock().unwrap_or_else(|e| e.into_inner());
            tried.remove(name);
            let mut dbs = self.lock();
            let entry = dbs
                .remove(name)
                .ok_or_else(|| not_found("database", name))?;
            let mut changing = self.changing.lock().unwrap_or_else(|e| e.into_inner());
            changing.insert(name.to_owned());
            let reserved = Reserved {
                names: &self.changing,
                name: name.to_owned(),
            };
            (entry, reserved)
        };
        // Grants go first: if the drop fails half-way, access is tighter,
        // never looser, and a database created later under this name
        // does not inherit them.
        self.access.forget(name, None).map_err(access_error)?;
        let dir = if let Entry::Open(worker) = entry {
            // Wait for running jobs, then close the files before removing
            // them.
            worker.stop();
            // Its kept documents can never be asked for again. One a
            // request still decoding keeps after this is found by nobody
            // either, and goes when the cache needs its room.
            self.documents.forget(worker.incarnation);
            worker.dir().to_path_buf()
        } else {
            self.root.join(names::directory(name)?)
        };
        let mut id = [0u8; 8];
        getrandom::fill(&mut id).map_err(|e| storage_error(format!("no random name: {e}")))?;
        let temp = self
            .root
            .join(format!("{TEMP_PREFIX}dropping-{}", u64::from_le_bytes(id)));
        // Renamed first, so a crash mid-way leaves only a temporary
        // directory, which the next start removes.
        fs::rename(&dir, &temp).map_err(|e| io_error("rename", &dir, &e))?;
        fs::remove_dir_all(&temp).map_err(|e| io_error("remove", &temp, &e))
    }

    pub(crate) fn create_collection(
        &self,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<(), EngineError> {
        let segments = names::path("collection", path)?;
        names::database(database)?;
        self.check(user, &Action::ManageCollection { database, path })?;
        self.disk.check(&self.root, 0)?;
        let parent = parent(&segments, path).map(str::to_owned);
        let path = path.to_owned();
        self.call(database, move |ctx| {
            Box::pin(in_txn(ctx, async move |txn| {
                let snapshot = txn.snapshot();
                if let Some(parent) = &parent {
                    let found = ctx.catalog.collection(snapshot, parent).await;
                    if found.map_err(catalog_error)?.is_none() {
                        return Err(not_found("collection", parent));
                    }
                }
                if let Ok((coll, name)) = split_document(&path) {
                    let doc = ctx.catalog.document(snapshot, &coll, &name).await;
                    if doc.map_err(catalog_error)?.is_some() {
                        return Err(exists("document", &path));
                    }
                }
                ctx.catalog
                    .create_collection(txn, &path, CollectionSettings::default())
                    .await
                    .map_err(catalog_error)?;
                Ok(())
            }))
        })
    }

    pub(crate) fn drop_collection(
        &self,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<(), EngineError> {
        names::path("collection", path)?;
        names::database(database)?;
        self.check(user, &Action::ManageCollection { database, path })?;
        self.worker(database)?;
        self.access
            .forget(database, Some(path))
            .map_err(access_error)?;
        let path = path.to_owned();
        self.call(database, move |ctx| {
            Box::pin(in_txn(ctx, async move |txn| {
                let snapshot = txn.snapshot();
                let all = ctx.catalog.collections(snapshot).await;
                let prefix = format!("{path}/");
                let mut found = false;
                for c in all.map_err(catalog_error)? {
                    if c.name == path || c.name.starts_with(&prefix) {
                        found = true;
                        ctx.catalog
                            .drop_collection(txn, &c.name)
                            .await
                            .map_err(catalog_error)?;
                    }
                }
                if found {
                    Ok(())
                } else {
                    Err(not_found("collection", &path))
                }
            }))
        })
    }

    pub(crate) fn store_document(
        &self,
        user: &str,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.store(
            user,
            database,
            path,
            mode,
            data,
            DocumentKind::Xml,
            expected,
            Scope::Auto,
        )
    }

    /// Stores a binary resource (architecture invariant 7): any bytes,
    /// kept as they are. Like [`Resources::store_document`] otherwise; a
    /// binary resource and an XML document share one name space.
    pub(crate) fn store_binary(
        &self,
        user: &str,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.store(
            user,
            database,
            path,
            mode,
            data,
            DocumentKind::Binary,
            expected,
            Scope::Auto,
        )
    }

    /// [`Resources::store_document`] in `scope` (U-05).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn store_document_in(
        &self,
        user: &str,
        scope: Scope,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.store(
            user,
            database,
            path,
            mode,
            data,
            DocumentKind::Xml,
            expected,
            scope,
        )
    }

    /// [`Resources::store_binary`] in `scope`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn store_binary_in(
        &self,
        user: &str,
        scope: Scope,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.store(
            user,
            database,
            path,
            mode,
            data,
            DocumentKind::Binary,
            expected,
            scope,
        )
    }

    /// Stores `data` at `path`; with `expected`, only if the document there
    /// has that version (`urdr:RES0004` otherwise). The check and the
    /// store run in one job on the database's thread, so no other store
    /// comes between them. Returns the new version.
    #[allow(clippy::too_many_arguments)]
    fn store(
        &self,
        user: &str,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        kind: DocumentKind,
        expected: Option<&Version>,
        scope: Scope,
    ) -> Result<Version, EngineError> {
        let (collection, name) = split_document(path)?;
        names::database(database)?;
        self.check(
            user,
            &Action::Write {
                database,
                collection: &collection,
            },
        )?;
        let size = on_disk(data.len(), kind == DocumentKind::Xml);
        self.disk.check(&self.root, size)?;
        let path = path.to_owned();
        let expected = expected.cloned();
        // XML is parsed here, on the caller's thread, so the database
        // thread only stores it: a client with several documents in flight
        // has the next one parsed while the last one is stored. A parse
        // error is reported where storing would have found it, after the
        // checks below.
        let content = match kind {
            DocumentKind::Xml if data.len() > STREAM_MIN_BYTES => Content::LargeXml(data),
            DocumentKind::Xml => {
                let parsed = ParsedDocument::parse(&data);
                drop(data);
                Content::Xml(parsed)
            }
            DocumentKind::Binary => Content::Binary(data),
        };
        let user = user.to_owned();
        self.call(database, move |ctx| {
            Box::pin(in_scope(ctx, scope, user, async move |txn| {
                let snapshot = txn.snapshot();
                let coll = ctx.catalog.collection(snapshot, &collection).await;
                if coll.map_err(catalog_error)?.is_none() {
                    return Err(not_found("collection", &collection));
                }
                let as_collection = ctx.catalog.collection(snapshot, &path).await;
                if as_collection.map_err(catalog_error)?.is_some() {
                    return Err(exists("collection", &path));
                }
                let present = ctx.catalog.document(snapshot, &collection, &name).await;
                let current = present.map_err(catalog_error)?.map(|d| d.version);
                let present = current.is_some();
                match mode {
                    StoreMode::Create if present => return Err(exists("document", &path)),
                    StoreMode::Replace if !present => return Err(not_found("document", &path)),
                    _ => {}
                }
                check_version(&path, current, expected.as_ref())?;
                if let Content::Xml(Err(e)) = content {
                    return Err(catalog_error(CatalogError::Store(e)));
                }
                ctx.txns.writing();
                let info = match content {
                    Content::Xml(Ok(parsed)) => {
                        ctx.catalog
                            .store_parsed(txn, &collection, &name, parsed)
                            .await
                    }
                    Content::Xml(Err(e)) => Err(CatalogError::Store(e)),
                    Content::LargeXml(data) => {
                        ctx.catalog.store_xml(txn, &collection, &name, &data).await
                    }
                    Content::Binary(data) => {
                        ctx.catalog
                            .store_binary(txn, &collection, &name, &data)
                            .await
                    }
                }
                .map_err(catalog_error)?;
                Ok(Version::of(info.version))
            }))
        })
    }

    /// Saves what an update query changed (U-04), in one transaction on
    /// the database's thread: new versions of documents, then renames,
    /// deletions and the documents `fn:put` stores; returns how many
    /// documents changed. Needs `write` on the collection of each
    /// document it changes, and of each it creates, moves or deletes.
    ///
    /// # Errors
    /// `urdr:PERM0001` without `write`; `urdr:TXN0001` if a document the
    /// query read is not at that version any more, and then nothing
    /// changes; `urdr:RES0001` for a missing document or collection,
    /// `urdr:RES0002` for a rename onto a document that exists; what
    /// storing fails with.
    pub(crate) fn save_versions(
        &self,
        user: &str,
        scope: Scope,
        changes: crate::update::Changes,
    ) -> Result<u64, EngineError> {
        let database = changes.database.clone();
        names::database(&database)?;
        let mut paths: Vec<&str> = changes.documents.iter().map(|c| c.path.as_str()).collect();
        paths.extend(changes.deletes.iter().map(String::as_str));
        paths.extend(changes.puts.iter().map(|(p, _)| p.as_str()));
        for (from, to) in &changes.renames {
            paths.push(from);
            paths.push(to);
        }
        for path in paths {
            let (collection, _) = split_document(path)?;
            self.check(
                user,
                &Action::Write {
                    database: &database,
                    collection: &collection,
                },
            )?;
        }
        // Deleting whole documents makes room; everything else writes.
        if !(changes.documents.is_empty() && changes.renames.is_empty() && changes.puts.is_empty())
        {
            self.disk.check(&self.root, 0)?;
        }
        let user = user.to_owned();
        self.call(&database, move |ctx| {
            Box::pin(in_scope(ctx, scope, user, async move |txn| {
                let snapshot = txn.snapshot();
                for (path, old) in &changes.unchanged {
                    let (collection, name) = split_document(path)?;
                    let now = ctx.catalog.document(snapshot, &collection, &name).await;
                    let now = now.map_err(catalog_error)?.map(|d| (d.id, d.version));
                    if now != Some((old.doc_id(), old.version())) {
                        return Err(conflict(&format!("document {path}")));
                    }
                }
                ctx.txns.writing();
                for c in &changes.documents {
                    let (collection, name) = split_document(&c.path)?;
                    let saved = ctx
                        .catalog
                        .update_xml(txn, &collection, &name, &c.old, &c.events, &c.kept)
                        .await;
                    match saved {
                        Ok(_) => {}
                        Err(CatalogError::Changed(what) | CatalogError::NotFound(what)) => {
                            return Err(conflict(&what));
                        }
                        Err(e) => return Err(catalog_error(e)),
                    }
                }
                for (from, to) in &changes.renames {
                    let from = split_document(from)?;
                    let to = split_document(to)?;
                    ctx.catalog
                        .move_document(txn, (&from.0, &from.1), (&to.0, &to.1))
                        .await
                        .map_err(catalog_error)?;
                }
                for path in &changes.deletes {
                    let (collection, name) = split_document(path)?;
                    let deleted = ctx.catalog.delete_document(txn, &collection, &name).await;
                    if !deleted.map_err(catalog_error)? {
                        return Err(not_found("document", path));
                    }
                }
                for (path, events) in &changes.puts {
                    let (collection, name) = split_document(path)?;
                    if ctx
                        .catalog
                        .collection(snapshot, path)
                        .await
                        .map_err(catalog_error)?
                        .is_some()
                    {
                        return Err(exists("collection", path));
                    }
                    ctx.catalog
                        .store_events(txn, &collection, &name, events)
                        .await
                        .map_err(catalog_error)?;
                }
                Ok(changes.count)
            }))
        })
    }

    /// A stored document, decoded, for queries and for retrieval.
    pub(crate) fn document(
        &self,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<Arc<StoredDocument>, EngineError> {
        self.document_in(user, Scope::Auto, database, path)
    }

    /// [`Resources::document`] in `scope`: in an open transaction, as the
    /// transaction sees it (U-05).
    pub(crate) fn document_in(
        &self,
        user: &str,
        scope: Scope,
        database: &str,
        path: &str,
    ) -> Result<Arc<StoredDocument>, EngineError> {
        let (collection, name) = split_document(path)?;
        names::database(database)?;
        self.check(
            user,
            &Action::Read {
                database,
                collection: &collection,
            },
        )?;
        let worker = self.worker(database)?;
        let uri = format!("/{collection}/{name}");
        let path = path.to_owned();
        let user = user.to_owned();
        // The database's thread fetches the document's chunks; they are
        // decoded here, on the caller's thread (decision
        // `caller-thread-decode`).
        let first = worker.call(move |ctx| {
            Box::pin(async move {
                let snapshot = crate::txns::snapshot(ctx, scope, &user)?;
                let info = ctx.catalog.document(&snapshot, &collection, &name).await;
                match info.map_err(catalog_error)? {
                    Some(d) if d.kind == DocumentKind::Xml => {
                        fetch_xml(ctx, snapshot, scope, &d, path).await
                    }
                    Some(_) => Err(EngineError::new(
                        ErrorCode::RES0001,
                        format!("{path:?} is a binary resource, not an XML document"),
                    )),
                    None => Err(not_found("document", &path)),
                }
            })
        })?;
        decoded_xml(&worker, first, uri)
    }

    /// What the stored document at `path` is now, without reading it: the
    /// database's incarnation and the document's version, which changes
    /// whenever its content does. Needs `read`, like
    /// reading it.
    ///
    /// # Errors
    /// `urdr:PERM0001` without `read`, `urdr:RES0001` if there is none.
    pub(crate) fn stamp(
        &self,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<(u64, u64), EngineError> {
        let (collection, name) = split_document(path)?;
        names::database(database)?;
        self.check(
            user,
            &Action::Read {
                database,
                collection: &collection,
            },
        )?;
        let worker = self.worker(database)?;
        let path = path.to_owned();
        let user = user.to_owned();
        let version = worker.call(move |ctx| {
            Box::pin(async move {
                let snapshot = crate::txns::snapshot(ctx, Scope::Auto, &user)?;
                let info = ctx.catalog.document(&snapshot, &collection, &name).await;
                Ok(info
                    .map_err(catalog_error)?
                    .ok_or_else(|| not_found("document", &path))?
                    .version)
            })
        })?;
        Ok((worker.incarnation, version))
    }

    /// A stored XML document or binary resource, whichever `path` names,
    /// with its version, both read in one snapshot.
    pub(crate) fn resource(
        &self,
        user: &str,
        database: &str,
        path: &str,
    ) -> Result<(Found, Version), EngineError> {
        self.resource_in(user, Scope::Auto, database, path)
    }

    /// [`Resources::resource`] in `scope`: as an open transaction sees it,
    /// its own changes included.
    pub(crate) fn resource_in(
        &self,
        user: &str,
        scope: Scope,
        database: &str,
        path: &str,
    ) -> Result<(Found, Version), EngineError> {
        let (collection, name) = split_document(path)?;
        names::database(database)?;
        self.check(
            user,
            &Action::Read {
                database,
                collection: &collection,
            },
        )?;
        let worker = self.worker(database)?;
        let uri = format!("/{collection}/{name}");
        let path = path.to_owned();
        let user = user.to_owned();
        let (found, version) = worker.call(move |ctx| {
            Box::pin(async move {
                let snapshot = crate::txns::snapshot(ctx, scope, &user)?;
                let info = ctx.catalog.document(&snapshot, &collection, &name).await;
                let info = info
                    .map_err(catalog_error)?
                    .ok_or_else(|| not_found("document", &path))?;
                let version = Version::of(info.version);
                match info.kind {
                    DocumentKind::Xml => {
                        let first = fetch_xml(ctx, snapshot, scope, &info, path).await?;
                        Ok((Ok(first), version))
                    }
                    DocumentKind::Binary => {
                        let data = ctx
                            .catalog
                            .read_binary(&snapshot, &collection, &name)
                            .await
                            .map_err(catalog_error)?
                            .ok_or_else(|| not_found("document", &path))?;
                        Ok((Err(data), version))
                    }
                }
            })
        })?;
        // An XML document's chunks are decoded here, on the caller's
        // thread (decision `caller-thread-decode`).
        let found = match found {
            Ok(first) => Found::Xml(decoded_xml(&worker, first, uri)?),
            Err(data) => Found::Binary(data),
        };
        Ok((found, version))
    }

    /// Every database, in name order, whoever may see it: for the work
    /// of the program that runs the engine.
    pub(crate) fn all_databases(&self) -> Vec<String> {
        self.lock().keys().cloned().collect()
    }

    /// The databases `user` can see: all of them for a user who may
    /// manage them or read any of their collections.
    pub(crate) fn databases(&self, user: &str) -> Result<Vec<String>, EngineError> {
        let all: Vec<(String, bool)> = self
            .lock()
            .iter()
            .map(|(name, entry)| (name.clone(), matches!(entry, Entry::Open(_))))
            .collect();
        let mut out = Vec::new();
        for (name, open) in all {
            // A database dropped meanwhile, or one with nothing to read,
            // is left out. One that is unavailable is shown to those who
            // can do something about it.
            let seen = if open {
                self.collections(user, &name).is_ok()
            } else {
                self.access.allowed(user, &Action::DropDatabase(&name))
            };
            if seen {
                out.push(name);
            }
        }
        Ok(out)
    }

    /// The paths of the collections of `database` that `user` may read,
    /// in path order (a collection before the ones inside it).
    ///
    /// A user who may not manage the database and can read none of its
    /// collections gets `urdr:PERM0001`, whether or not it exists, so the
    /// answer does not reveal database names.
    pub(crate) fn collections(
        &self,
        user: &str,
        database: &str,
    ) -> Result<Vec<String>, EngineError> {
        self.collections_in(user, Scope::Auto, database)
    }

    /// Like [`collections`](Self::collections), as `scope` sees the
    /// database: in an open transaction, those of its snapshot.
    pub(crate) fn collections_in(
        &self,
        user: &str,
        scope: Scope,
        database: &str,
    ) -> Result<Vec<String>, EngineError> {
        if let Some(denied) = self.unknown_database(user, database)? {
            return Err(denied);
        }
        let owner = user.to_owned();
        let all = self.call(database, move |ctx| {
            Box::pin(async move { collection_names(ctx, scope, &owner).await })
        })?;
        readable(&self.access, user, database, all)
    }

    /// Checks `database`'s name, and the error a user who may not manage
    /// it gets when it is not open ([`collections`](Self::collections)),
    /// so the answer does not reveal database names.
    fn unknown_database(
        &self,
        user: &str,
        database: &str,
    ) -> Result<Option<EngineError>, EngineError> {
        names::database(database)?;
        let manager = self.access.allowed(user, &Action::DropDatabase(database));
        if !manager && self.worker(database).is_err() {
            return Ok(self.check(user, &Action::DropDatabase(database)).err());
        }
        Ok(None)
    }

    /// The documents and binary resources directly in `collection`, by
    /// name. Needs read access to it.
    pub(crate) fn contents(
        &self,
        user: &str,
        database: &str,
        collection: &str,
    ) -> Result<Vec<ResourceInfo>, EngineError> {
        self.contents_in(user, Scope::Auto, database, collection)
    }

    /// Like [`contents`](Self::contents), as `scope` sees the collection.
    pub(crate) fn contents_in(
        &self,
        user: &str,
        scope: Scope,
        database: &str,
        collection: &str,
    ) -> Result<Vec<ResourceInfo>, EngineError> {
        names::path("collection", collection)?;
        names::database(database)?;
        self.check(
            user,
            &Action::Read {
                database,
                collection,
            },
        )?;
        let collection = collection.to_owned();
        let user = user.to_owned();
        self.call(database, move |ctx| {
            Box::pin(async move {
                let snapshot = crate::txns::snapshot(ctx, scope, &user)?;
                let found = ctx.catalog.collection(&snapshot, &collection).await;
                if found.map_err(catalog_error)?.is_none() {
                    return Err(not_found("collection", &collection));
                }
                let docs = ctx.catalog.documents(&snapshot, &collection).await;
                let mut out: Vec<ResourceInfo> = docs
                    .map_err(catalog_error)?
                    .into_iter()
                    .map(|d| ResourceInfo {
                        version: Version::of(d.version),
                        name: d.name,
                        kind: match d.kind {
                            DocumentKind::Xml => ResourceKind::Xml,
                            DocumentKind::Binary => ResourceKind::Binary,
                        },
                        size: d.size,
                        created: d.created,
                        changed: d.changed,
                    })
                    .collect();
                out.sort_by(|a, b| a.name.cmp(&b.name));
                Ok(out)
            })
        })
    }

    /// A query's plan as [`Resources::prepare_query`] would make it for a
    /// document in `path`'s collection, without reading the document or
    /// any index: only the collection's declared range indexes are looked
    /// up, so `EXPLAIN` shows the plan the query would run with. Needs read
    /// access, as running the query does.
    pub(crate) fn plan_for(
        &self,
        user: &str,
        database: &str,
        path: &str,
        plan: Op,
    ) -> Result<Op, EngineError> {
        let (collection, _) = split_document(path)?;
        names::database(database)?;
        self.check(
            user,
            &Action::Read {
                database,
                collection: &collection,
            },
        )?;
        self.call(database, move |ctx| {
            Box::pin(async move {
                let snapshot = ctx.db.snapshot();
                // A bulk import defers the indexes (decision
                // `bulk-import`): the plan walks until they are built.
                if ctx
                    .catalog
                    .collection(&snapshot, &collection)
                    .await
                    .map_err(catalog_error)?
                    .is_some_and(|c| c.indexes_deferred)
                {
                    return Ok(plan);
                }
                let indexes = ctx
                    .catalog
                    .indexes(&snapshot, &collection)
                    .await
                    .map_err(catalog_error)?;
                Ok(use_range_indexes(plan, &keys::specs(&indexes)))
            })
        })
    }

    /// Rewrites each `ft:search` a declared full-text index answers into a
    /// full-text scan of it (FT-03): a search of paths from
    /// `collection("db/c")` or `doc("db/c/d")` that are all unit paths of
    /// one of the collection's full-text indexes, when the collection has
    /// no sub-collection the user may read. Other searches stay, and
    /// search the nodes directly. `context` is the context document,
    /// whose collection is the default one.
    pub(crate) fn use_fulltext(
        &self,
        user: &str,
        context: Option<&crate::DocumentRef>,
        plan: Op,
        values: &HashMap<VarName, AtomicValue>,
    ) -> Result<Op, EngineError> {
        let default = context.map(|doc| {
            let coll = doc.path.rsplit_once('/').map_or("", |(c, _)| c);
            (doc.database.clone(), coll.to_owned())
        });
        // Each candidate's number, collection, paths, whether it searches
        // by lemma and its `language` option, per database.
        type Wanted = (
            usize,
            String,
            Vec<urdr_xq_plan::IndexPath>,
            bool,
            Option<urdr_fulltext::Language>,
        );
        let mut by_db: BTreeMap<String, Vec<Wanted>> = BTreeMap::new();
        let candidates = fulltext_candidates(&plan);
        if candidates.is_empty() {
            return Ok(plan);
        }
        let mut readable: HashMap<String, BTreeSet<String>> = HashMap::new();
        for (i, c) in candidates.iter().enumerate() {
            let Some((db, over)) = available::source_over(c.source, default.as_ref(), values, None)
            else {
                continue;
            };
            if !readable.contains_key(&db) {
                // A database the user may not read answers nothing.
                let r = self.collections(user, &db).unwrap_or_default();
                readable.insert(db.clone(), r.into_iter().collect());
            }
            let Some(coll) = available::search_collection(&over, &readable[&db]) else {
                continue;
            };
            by_db.entry(db).or_default().push((
                i,
                coll,
                c.paths.clone(),
                c.lemma,
                c.language.as_deref().map(urdr_fulltext::Language::from_tag),
            ));
        }
        let mut chosen: HashMap<usize, String> = HashMap::new();
        for (db, wants) in by_db {
            let found = self.call(&db, move |ctx| {
                Box::pin(async move {
                    let snapshot = ctx.db.snapshot();
                    let mut out = Vec::new();
                    let mut indexes: HashMap<String, Vec<urdr_catalog::FullTextInfo>> =
                        HashMap::new();
                    for (i, coll, paths, lemma, language) in wants {
                        if !indexes.contains_key(&coll) {
                            // A bulk import defers the indexes (decision
                            // `bulk-import`): the nodes are searched
                            // directly until they are built.
                            let deferred = ctx
                                .catalog
                                .collection(&snapshot, &coll)
                                .await
                                .map_err(catalog_error)?
                                .is_some_and(|c| c.indexes_deferred);
                            let found = if deferred {
                                Vec::new()
                            } else {
                                match ctx.catalog.fulltext_indexes(&snapshot, &coll).await {
                                    Ok(f) => f,
                                    Err(CatalogError::NotFound(_)) => Vec::new(),
                                    Err(e) => return Err(catalog_error(e)),
                                }
                            };
                            indexes.insert(coll.clone(), found);
                        }
                        // A search by lemma needs an index with lemmas
                        // (FT-07), and a search with option `language` an
                        // index of that default language; without one the
                        // nodes are searched directly, as asked.
                        let usable: Vec<urdr_catalog::FullTextInfo> = indexes[&coll]
                            .iter()
                            .filter(|info| !lemma || info.def.lemmas)
                            .filter(|info| language.is_none_or(|l| l == info.def.language))
                            .cloned()
                            .collect();
                        if let Some(info) = available::choose_index(&usable, &paths) {
                            out.push((i, info.name.clone()));
                        }
                    }
                    Ok(out)
                })
            });
            // A database that cannot be read answers nothing here; the
            // query reports it when it reads the documents.
            if let Ok(found) = found {
                chosen.extend(found);
            }
        }
        let mut i = 0;
        Ok(use_fulltext_indexes(plan, &mut |_| {
            let name = chosen.remove(&i);
            i += 1;
            name
        }))
    }

    /// Reads the documents a query needs and prepares its plan, before the
    /// query runs (the maintainer's choice: the evaluator never waits for
    /// storage): the context document, if any, and those that `fn:doc`,
    /// `fn:collection` and `fn:uri-collection` name, through the indexes
    /// where the plan allows (decisions `collection-uris` and
    /// `collection-reads`). One snapshot per database. The plan is
    /// rewritten for the context collection's declared range indexes.
    /// `values` holds the external variables bound to a single atomic
    /// value, for range bounds, value lookups and document names.
    ///
    /// Reading the context document needs read access to its collection,
    /// as before; other documents the user may not read are simply not
    /// available, and the function naming them raises `FODC0002`.
    ///
    /// With `best_first`, a full-text search whose hits the query uses
    /// only through `(SCAN[P])[position() le N]` gets only its best few
    /// hits, and only their documents are read (decision
    /// `best-hits-first`); the caller runs the query again without it if
    /// the query runs past them.
    ///
    /// Relative URIs of document functions resolve against `base`, the
    /// static base URI, when there is one (a stylesheet's). The context
    /// document is then read whole: it is the stylesheet's source, which
    /// is transformed whatever its plan says.
    #[allow(clippy::too_many_arguments)] // Three call sites, each with its own settings.
    pub(crate) fn prepare(
        self: &Arc<Self>,
        user: &str,
        context: Option<&crate::DocumentRef>,
        plan: Op,
        values: HashMap<VarName, AtomicValue>,
        memory: Option<usize>,
        best_first: bool,
        base: Option<&str>,
        txn: Option<(&str, u64)>,
    ) -> Result<(Op, Available), EngineError> {
        let context = match context {
            Some(doc) => {
                let (collection, _) = split_document(&doc.path)?;
                names::database(&doc.database)?;
                self.check(
                    user,
                    &Action::Read {
                        database: &doc.database,
                        collection: &collection,
                    },
                )?;
                Some((doc.database.clone(), doc.path.clone()))
            }
            None => None,
        };
        let wanted = available::Plan::of(&plan, context.as_ref(), &values, best_first, base);
        // Made first, so the snapshots pinned for it are released however
        // the reads below end (decision `late-reads`).
        let wanted_late = wanted.computed;
        let pieces = wanted.databases.values().any(|w| w.pieces);
        let late = (wanted_late || pieces).then(|| crate::late::LateReads::new(self, user, txn));
        let mut out = Available {
            default: wanted.default.clone(),
            outside: Some(crate::outside::Outside::new(
                self.sandbox(),
                Arc::clone(&self.access),
                user,
                memory,
                self.tls(),
            )),
            ..Available::default()
        };
        let mut plan = Some(plan);
        let values = Arc::new(values);
        for (db, mut w) in wanted.databases {
            let is_context = w.context.is_some();
            w.context_partial &= base.is_none();
            // The collections the user may read, then the read, in one
            // job of the database's thread: each job is two thread
            // switches, a good part of a short lookup's time.
            let unknown = self.unknown_database(user, &db)?;
            if let Some(e) = unknown {
                if is_context {
                    return Err(e);
                }
                out.failed
                    .insert(db.clone(), available::database_error(&db, &e));
                continue;
            }
            let job_plan = if is_context { plan.take() } else { None };
            let values = Arc::clone(&values);
            let name = db.clone();
            let scope = match txn {
                Some((d, id)) if d == db => Scope::Open(id),
                _ => Scope::Auto,
            };
            let user = user.to_owned();
            let access = Arc::clone(&self.access);
            // One handle for the job, the decoding and the kept
            // documents, so that all three are about the same database
            // even if it is dropped and created again meanwhile.
            let worker = self.worker(&db);
            let result = worker.clone().and_then(|worker| {
                let kept = (Arc::clone(&self.documents), worker.incarnation);
                worker.call(move |ctx| {
                    Box::pin(async move {
                        let all = match collection_names(ctx, Scope::Auto, &user).await {
                            Ok(all) => all,
                            Err(e) => return Ok(Err(e)),
                        };
                        w.readable = match readable(&access, &user, &name, all) {
                            Ok(c) => c.into_iter().collect(),
                            Err(e) => return Ok(Err(e)),
                        };
                        let p = job_plan.map(|p| (p, &*values));
                        let kept = (&*kept.0, kept.1);
                        available::read(ctx, &name, &w, memory, p, (scope, &user), kept)
                            .await
                            .map(Ok)
                    })
                })
            });
            // A failure to list the collections, as before this read was
            // one job: the database fails, or the query if it is the
            // context's.
            let result = match result {
                Ok(Err(e)) => {
                    if is_context {
                        return Err(e);
                    }
                    out.failed
                        .insert(db.clone(), available::database_error(&db, &e));
                    continue;
                }
                Ok(Ok(mut read)) => {
                    if let (Some(late), Some(pin)) = (&late, read.0.pin.take()) {
                        late.adopt(&db, pin);
                        if let (Ok(worker), false) = (&worker, read.0.listed.is_empty()) {
                            let pinned = (pin, late.under());
                            read.0
                                .in_pieces(&db, worker, &self.documents, pinned, memory);
                        }
                    }
                    Ok(read)
                }
                Err(e) => Err(e),
            };
            // The database's thread fetched the documents' chunks; they
            // are decoded here, on the caller's thread.
            let result = result.and_then(|(mut got, rewritten)| {
                got.decode(&db, &*worker?, &self.documents)?;
                Ok((got, rewritten))
            });
            match result {
                Ok((got, rewritten)) => {
                    if let Some(p) = rewritten {
                        plan = Some(p);
                    }
                    out.databases.insert(db, got);
                }
                Err(e)
                    if !is_context
                        && e.code != ErrorCode::LIMT0001
                        && e.code != ErrorCode::LIMT0005 =>
                {
                    out.failed
                        .insert(db.clone(), available::database_error(&db, &e));
                }
                Err(e) => return Err(e),
            }
        }
        let plan = plan.ok_or_else(|| storage_error("the query plan was lost"))?;
        if wanted_late {
            out.late = late;
        } else {
            out.pinned = late;
        }
        Ok((plan, out))
    }

    /// Declares range index `name` on `collection` and builds it for the
    /// documents already there.
    pub(crate) fn create_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        name: &str,
        def: RangeIndexDef,
    ) -> Result<(), EngineError> {
        names::database(database)?;
        self.check(
            user,
            &Action::ManageCollection {
                database,
                path: collection,
            },
        )?;
        self.disk.check(&self.root, 0)?;
        let collection = collection.to_owned();
        let name = name.to_owned();
        self.call(database, move |ctx| {
            Box::pin(in_txn(ctx, async move |txn| {
                ctx.catalog
                    .create_index(txn, &collection, &name, def)
                    .await
                    .map(|_| ())
                    .map_err(catalog_error)
            }))
        })
    }

    /// Declares full-text index `name` on `collection` and builds it.
    pub(crate) fn create_fulltext_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        name: &str,
        def: urdr_fulltext::FullTextDef,
    ) -> Result<(), EngineError> {
        names::database(database)?;
        self.check(
            user,
            &Action::ManageCollection {
                database,
                path: collection,
            },
        )?;
        self.disk.check(&self.root, 0)?;
        let collection = collection.to_owned();
        let name = name.to_owned();
        self.call(database, move |ctx| {
            Box::pin(in_txn(ctx, async move |txn| {
                ctx.catalog
                    .create_fulltext_index(txn, &collection, &name, def)
                    .await
                    .map(|_| ())
                    .map_err(catalog_error)
            }))
        })
    }

    /// Drops full-text index `name` of `collection`.
    pub(crate) fn drop_fulltext_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        name: &str,
    ) -> Result<(), EngineError> {
        names::database(database)?;
        self.check(
            user,
            &Action::ManageCollection {
                database,
                path: collection,
            },
        )?;
        let collection = collection.to_owned();
        let name = name.to_owned();
        self.call(database, move |ctx| {
            Box::pin(in_txn(ctx, async move |txn| {
                ctx.catalog
                    .drop_fulltext_index(txn, &collection, &name)
                    .await
                    .map_err(catalog_error)
            }))
        })
    }

    /// Drops range index `name` of `collection`.
    pub(crate) fn drop_index(
        &self,
        user: &str,
        database: &str,
        collection: &str,
        name: &str,
    ) -> Result<(), EngineError> {
        names::database(database)?;
        self.check(
            user,
            &Action::ManageCollection {
                database,
                path: collection,
            },
        )?;
        let collection = collection.to_owned();
        let name = name.to_owned();
        self.call(database, move |ctx| {
            Box::pin(in_txn(ctx, async move |txn| {
                ctx.catalog
                    .drop_index(txn, &collection, &name)
                    .await
                    .map_err(catalog_error)
            }))
        })
    }

    /// Deletes a document; with `expected`, only if it has that version
    /// (`urdr:RES0004` otherwise).
    pub(crate) fn delete_document(
        &self,
        user: &str,
        database: &str,
        path: &str,
        expected: Option<&Version>,
    ) -> Result<(), EngineError> {
        self.delete_document_in(user, Scope::Auto, database, path, expected)
    }

    /// [`Resources::delete_document`] in `scope` (U-05).
    pub(crate) fn delete_document_in(
        &self,
        user: &str,
        scope: Scope,
        database: &str,
        path: &str,
        expected: Option<&Version>,
    ) -> Result<(), EngineError> {
        let (collection, name) = split_document(path)?;
        names::database(database)?;
        self.check(
            user,
            &Action::Write {
                database,
                collection: &collection,
            },
        )?;
        let path = path.to_owned();
        let expected = expected.cloned();
        let user = user.to_owned();
        self.call(database, move |ctx| {
            Box::pin(in_scope(ctx, scope, user, async move |txn| {
                let coll = ctx.catalog.collection(txn.snapshot(), &collection).await;
                if coll.map_err(catalog_error)?.is_none() {
                    return Err(not_found("document", &path));
                }
                if expected.is_some() {
                    let doc = ctx
                        .catalog
                        .document(txn.snapshot(), &collection, &name)
                        .await;
                    let current = doc.map_err(catalog_error)?.map(|d| d.version);
                    check_version(&path, current, expected.as_ref())?;
                }
                let present = ctx
                    .catalog
                    .document(txn.snapshot(), &collection, &name)
                    .await;
                if present.map_err(catalog_error)?.is_none() {
                    return Err(not_found("document", &path));
                }
                ctx.txns.writing();
                let deleted = ctx.catalog.delete_document(txn, &collection, &name).await;
                if deleted.map_err(catalog_error)? {
                    Ok(())
                } else {
                    Err(not_found("document", &path))
                }
            }))
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use urdr_security::scram::ScramCredential;
    use urdr_xml_parse::{ParseOptions, parse_to_events};

    const A: &str = urdr_security::users::ADMIN_USER;

    fn setup() -> (tempfile::TempDir, Resources) {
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
        (dir, r)
    }

    fn code(r: Result<impl std::fmt::Debug, EngineError>) -> &'static str {
        r.unwrap_err().code.local_name
    }

    fn text(r: &Resources, path: &str) -> String {
        urdr_xml_serialize::write_events(&r.document(A, "d", path).unwrap().events())
    }

    /// Creating a database, as from a large backup, must not hold up the
    /// others: `build` runs while requests go on.
    #[test]
    fn other_databases_go_on_while_one_is_created() {
        let (dir, r) = setup();
        r.create_database_with(A, "e", |new, id| {
            r.store_document(A, "d", "c/a.xml", StoreMode::Create, b"<a/>".to_vec(), None)
                .unwrap();
            assert_eq!(r.databases(A).unwrap(), ["d"]);
            // Another one can be made and dropped, but not of this name,
            // and this one cannot be used yet.
            r.create_database(A, "f").unwrap();
            r.drop_database(A, "f").unwrap();
            assert_eq!(code(r.create_database(A, "e")), "RES0002");
            assert_eq!(code(r.create_collection(A, "e", "c")), "RES0001");
            assert_eq!(code(r.drop_database(A, "e")), "RES0001");
            r.start(new, Open::Create(id)).map(drop)
        })
        .unwrap();
        assert_eq!(r.databases(A).unwrap(), ["d", "e"]);
        r.create_collection(A, "e", "c").unwrap();

        // One that fails gives its name back and leaves nothing behind.
        let failed = r.create_database_with(A, "g", |_, _| Err(storage_error("no")));
        assert_eq!(code(failed), "STOR0001");
        let left: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with(TEMP_PREFIX) || n == "g")
            .collect();
        assert!(left.is_empty(), "{left:?}");
        r.create_database(A, "g").unwrap();
    }

    #[test]
    fn databases() {
        let (dir, r) = setup();
        assert_eq!(code(r.create_database(A, "d")), "RES0002");
        assert_eq!(code(r.create_database(A, "a/b")), "RES0003");
        r.create_database(A, "D").unwrap();
        assert!(dir.path().join("%44").is_dir());
        r.drop_database(A, "d").unwrap();
        assert_eq!(code(r.drop_database(A, "d")), "RES0001");
        assert!(!dir.path().join("d").exists());
        assert_eq!(code(r.create_collection(A, "d", "c")), "RES0001");
    }

    #[test]
    fn collections_need_parents() {
        let (_dir, r) = setup();
        assert_eq!(code(r.create_collection(A, "d", "x/y")), "RES0001");
        r.create_collection(A, "d", "c/sub").unwrap();
        assert_eq!(code(r.create_collection(A, "d", "c/sub")), "RES0002");
        assert_eq!(code(r.create_collection(A, "nope", "c")), "RES0001");
    }

    /// How much of the context document `d/c/big` query `q` reads: the
    /// number of elements in the tree it gets, and whether that is all.
    fn context_read(r: &Arc<Resources>, q: &str) -> (usize, bool) {
        let mut context = urdr_xq_analyze::StaticContext::new(
            urdr_xq_syntax::Language::XQuery,
            urdr_xq_syntax::Version::V3_1,
        );
        context.update = true;
        let module =
            urdr_xq_analyze::analyze_query(q, &context, &urdr_xq_analyze::NoModules).unwrap();
        let plan = urdr_xq_plan::use_path_index(urdr_xq_plan::lower(&module).unwrap());
        let doc = crate::DocumentRef {
            database: "d".into(),
            path: "c/big".into(),
        };
        let values = HashMap::new();
        let (_, got) = r
            .prepare(A, Some(&doc), plan, values, None, false, None, None)
            .unwrap();
        let doc = &got.databases["d"].docs["c/big"];
        let elements = doc
            .events()
            .iter()
            .filter(|e| matches!(e, urdr_xml_parse::Event::StartElement(_)))
            .count();
        (elements, !doc.is_partial())
    }

    /// Decision `context-reads`: a query that looks at its context
    /// document only through index scans gets their hits and what is
    /// above them.
    #[test]
    fn a_context_document_is_read_for_the_scans_over_it() {
        let (_dir, r) = setup();
        let r = Arc::new(r);
        // Random digits, so that it is big in storage too.
        let mut x = 1u64;
        let mut entry = |i: usize| {
            let text: String = (0..12)
                .map(|_| {
                    x = x.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
                    format!("{x:x}")
                })
                .collect();
            format!("<e id='{i}' n='{}'><k>{text}</k></e>", i % 100)
        };
        let entries: String = (0..4000).map(&mut entry).collect();
        let xml = format!("<r>{entries}</r>");
        let all = (8001, true);
        r.store_document(A, "d", "c/big", StoreMode::Create, xml.into_bytes(), None)
            .unwrap();
        for (q, read) in [
            ("//e[@id = '5']", (3, false)),
            ("//e[@id = '5'][empty(//e[@id = '9'])]", (5, false)),
            ("//e[@id = 'none']/k", (0, false)),
            ("1 + 1", (0, false)),
            ("collection('d/none')//e", (0, false)),
        ] {
            assert_eq!(context_read(&r, q), read, "{q}");
        }
        // An edit also gets the neighbours, but for nothing needs nothing.
        let (n, whole) = context_read(&r, "delete node //e[@id = '5']");
        assert!(n < 10 && !whole, "{n}");
        assert_eq!(
            context_read(&r, "delete node //e[@id = 'none']"),
            (0, false)
        );
        // Those that look elsewhere, or find more than 24 nodes.
        for q in [
            "delete node //e[@n = '5']",
            "//e[@n = '5']",
            "//e[@id = '5'], count(/r/node())",
            "//e[@id = '5']/following-sibling::e[1]",
            "//e[@id = '5'], .",
            "r/e[1]",
            "//e[@id = '5'], doc('d/c/big')/r/e[2]",
        ] {
            assert_eq!(context_read(&r, q), all, "{q}");
        }
        // It is kept now, and a query that changes nothing uses that.
        assert_eq!(context_read(&r, "//e[@id = '5']"), all);
        assert!(!context_read(&r, "delete node //e[@id = '5']").1);
    }

    #[test]
    fn a_stale_version_is_a_write_conflict() {
        // An update read version 1, and someone saved version 2 before
        // the update was saved (U-04).
        let (_dir, r) = setup();
        r.store_document(A, "d", "c/1.xml", StoreMode::Create, b"<a/>".to_vec(), None)
            .unwrap();
        let read = r.document(A, "d", "c/1.xml").unwrap();
        r.store_document(A, "d", "c/1.xml", StoreMode::Upsert, b"<b/>".to_vec(), None)
            .unwrap();
        let changes = || crate::update::Changes {
            database: "d".into(),
            unchanged: Vec::new(),
            documents: Vec::new(),
            renames: Vec::new(),
            deletes: Vec::new(),
            puts: Vec::new(),
            count: 1,
        };
        let change = |old: Arc<StoredDocument>| crate::update::Changes {
            documents: vec![crate::update::Change {
                path: "c/1.xml".into(),
                old,
                events: parse_to_events(b"<a><new/></a>", ParseOptions::default()).unwrap(),
                kept: vec![None, None],
            }],
            ..changes()
        };
        let e = r
            .save_versions(A, Scope::Auto, change(Arc::clone(&read)))
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::TXN0001);
        assert!(e.message.contains("c/1.xml"), "{}", e.message);
        assert_eq!(text(&r, "c/1.xml"), "<b/>");
        // So is deleting, renaming or replacing a document the update read
        // at an older version; one it did not read is not checked.
        let events = parse_to_events(b"<p/>", ParseOptions::default()).unwrap();
        let stale = |c: crate::update::Changes| crate::update::Changes {
            unchanged: vec![("c/1.xml".into(), Arc::clone(&read))],
            ..c
        };
        for c in [
            crate::update::Changes {
                deletes: vec!["c/1.xml".into()],
                ..changes()
            },
            crate::update::Changes {
                renames: vec![("c/1.xml".into(), "c/2.xml".into())],
                ..changes()
            },
            crate::update::Changes {
                puts: vec![("c/1.xml".into(), events.clone())],
                ..changes()
            },
        ] {
            let e = r.save_versions(A, Scope::Auto, stale(c)).unwrap_err();
            assert_eq!(e.code, ErrorCode::TXN0001);
            assert_eq!(text(&r, "c/1.xml"), "<b/>");
        }
        let put = crate::update::Changes {
            puts: vec![("c/1.xml".into(), events)],
            ..changes()
        };
        assert_eq!(r.save_versions(A, Scope::Auto, put).unwrap(), 1);
        assert_eq!(text(&r, "c/1.xml"), "<p/>");
        // With the version that is there, it is saved.
        let current = r.document(A, "d", "c/1.xml").unwrap();
        assert_eq!(r.save_versions(A, Scope::Auto, change(current)).unwrap(), 1);
        assert_eq!(text(&r, "c/1.xml"), "<a><new/></a>");
    }

    #[test]
    fn documents_round_trip() {
        let (_dir, r) = setup();
        let doc = "<?xml version=\"1.0\"?>\n<!-- c -->\n<a>&#233;<![CDATA[x]]></a>";
        r.store_document(A, "d", "c/1.xml", StoreMode::Create, doc.into(), None)
            .unwrap();
        // Character references are resolved; CDATA and the rest stay.
        assert_eq!(text(&r, "c/1.xml"), doc.replace("&#233;", "é"));
        assert_eq!(
            code(r.store_document(A, "d", "c/1.xml", StoreMode::Create, doc.into(), None)),
            "RES0002"
        );
        assert_eq!(
            code(r.store_document(A, "d", "c/2.xml", StoreMode::Replace, doc.into(), None)),
            "RES0001"
        );
        r.store_document(
            A,
            "d",
            "c/1.xml",
            StoreMode::Replace,
            b"<b/>".to_vec(),
            None,
        )
        .unwrap();
        assert_eq!(text(&r, "c/1.xml"), "<b/>");
        r.delete_document(A, "d", "c/1.xml", None).unwrap();
        assert_eq!(code(r.document(A, "d", "c/1.xml")), "RES0001");
        assert_eq!(code(r.delete_document(A, "d", "c/1.xml", None)), "RES0001");
    }

    #[test]
    fn bad_documents_are_refused() {
        let (_dir, r) = setup();
        assert_eq!(
            code(r.store_document(A, "d", "c/1.xml", StoreMode::Upsert, b"<a>".to_vec(), None)),
            "DOC0001"
        );
        assert_eq!(code(r.document(A, "d", "c/1.xml")), "RES0001");
        assert_eq!(
            code(r.store_document(A, "d", "1.xml", StoreMode::Upsert, b"<a/>".to_vec(), None)),
            "RES0003"
        );
        assert_eq!(
            code(r.store_document(A, "d", "x/1.xml", StoreMode::Upsert, b"<a/>".to_vec(), None)),
            "RES0001"
        );
    }

    #[test]
    fn documents_and_collections_do_not_share_paths() {
        let (_dir, r) = setup();
        r.create_collection(A, "d", "c/x").unwrap();
        assert_eq!(
            code(r.store_document(A, "d", "c/x", StoreMode::Upsert, b"<a/>".to_vec(), None)),
            "RES0002"
        );
        r.store_document(A, "d", "c/y", StoreMode::Upsert, b"<a/>".to_vec(), None)
            .unwrap();
        assert_eq!(code(r.create_collection(A, "d", "c/y")), "RES0002");
    }

    #[test]
    fn dropping_a_collection_drops_its_contents() {
        let (_dir, r) = setup();
        r.create_collection(A, "d", "c/sub").unwrap();
        r.create_collection(A, "d", "cc").unwrap();
        r.store_document(
            A,
            "d",
            "c/sub/1.xml",
            StoreMode::Upsert,
            b"<a/>".to_vec(),
            None,
        )
        .unwrap();
        r.store_document(
            A,
            "d",
            "cc/1.xml",
            StoreMode::Upsert,
            b"<a/>".to_vec(),
            None,
        )
        .unwrap();
        r.drop_collection(A, "d", "c").unwrap();
        assert_eq!(code(r.document(A, "d", "c/sub/1.xml")), "RES0001");
        assert!(r.document(A, "d", "cc/1.xml").is_ok());
        assert_eq!(code(r.create_collection(A, "d", "c/sub")), "RES0001");
        assert_eq!(code(r.drop_collection(A, "d", "c")), "RES0001");
    }

    #[test]
    fn cache_sizes_become_pages() {
        assert_eq!(cache_pages(1 << 30), (1 << 30) / PAGE_SIZE);
        assert_eq!(cache_pages(0), MIN_CACHE_PAGES);
        assert_eq!(
            cache_pages(u64::MAX),
            usize::try_from(u64::MAX / PAGE_SIZE as u64).unwrap_or(usize::MAX)
        );
    }

    #[test]
    fn data_survives_reopening() {
        let (dir, r) = setup();
        r.create_database(A, "Other").unwrap();
        r.store_document(
            A,
            "d",
            "c/1.xml",
            StoreMode::Upsert,
            b"<a>1</a>".to_vec(),
            None,
        )
        .unwrap();
        drop(r);
        // Unfinished creates and drops are cleaned up on open.
        fs::create_dir(dir.path().join("~creating-x")).unwrap();
        let r = Resources::open(
            dir.path(),
            Arc::new(AccessControl::in_memory(
                ScramCredential::new("password", 4096).unwrap(),
            )),
            &crate::OpenOptions::default(),
        )
        .unwrap();
        assert_eq!(text(&r, "c/1.xml"), "<a>1</a>");
        assert_eq!(code(r.create_database(A, "Other")), "RES0002");
        assert!(!dir.path().join("~creating-x").exists());
    }
}
