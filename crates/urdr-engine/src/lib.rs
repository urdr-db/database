//! Embeddable engine API: open a database, run queries, manage transactions.
//!
//! Layer: 6. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! **Unstable.** This API will change without notice until Urdr 1.0
//! (architecture invariant 20).
//!
//! # Status (Phase 1, slice 1)
//!
//! [`Engine`] manages databases, collections and documents on disk. Each
//! database is a directory under the engine's root with its own log; inside
//! it, the catalog (P1-13) and node store (P1-12) keep collections and XML
//! documents in transactions (P1-10), so committed data survives a crash or
//! restart. Every call is one transaction. [`Session::execute`] runs
//! queries on the evaluator as far as it goes (P1-03); unsupported
//! constructs fail with `urdr:NIMP0001`.
//!
//! Collections also hold binary resources ([`Session::store_binary`]),
//! kept byte for byte; [`Session::databases`], [`Session::collections`]
//! and [`Session::list`] show what is stored, as far as the user may read.
//!
//! [`Session::create_index`] declares a range index on a collection; its
//! key expressions run on the XQuery evaluator (decision 51), and queries
//! with that collection's documents as context use it where its answer is
//! exact (decision 56). [`Session::create_fulltext_index`] declares a
//! full-text index, which `ft:search` over its unit paths uses (FT-03).
//!
//! Every operation is checked against the users, roles and grants in an
//! [`AccessControl`] (P1-21, decision 46); a refused one fails with
//! `urdr:PERM0001`. Sessions with [`ServerPrivilege::ManageUsers`] can
//! change users, roles and grants.
//!
//! # Example
//!
//! ```
//! use std::sync::Arc;
//! use urdr_engine::{AccessControl, Engine, ScramCredential, StoreMode};
//!
//! # let dir = tempfile::tempdir().unwrap();
//! # let admin_password = "correct horse";
//! let access = AccessControl::in_memory(ScramCredential::new(admin_password, 4096).unwrap());
//! let engine = Engine::open(dir.path(), Arc::new(access))?;
//! let session = engine.session("admin");
//! session.create_database("dict")?;
//! session.create_collection("dict", "haller")?;
//! session.store_document("dict", "haller/1.xml", StoreMode::Create, b"<entry num=\"1\"/>".to_vec())?;
//! assert_eq!(&*session.retrieve_document("dict", "haller/1.xml")?, b"<entry num=\"1\"/>");
//! # Ok::<(), urdr_engine::EngineError>(())
//! ```
#![forbid(unsafe_code)]

mod available;
mod backup;
mod backup_check;
mod bulk;
mod check;
mod checkpoints;
mod compact;
mod copies;
mod counted;
mod disk_reserve;
mod doc_cache;
mod doc_reads;
mod error;
mod fetch;
mod folder_lock;
mod format;
mod fulltext;
mod import;
mod index_list;
mod kept_limits;
mod keys;
mod late;
mod names;
mod openings;
mod outline;
mod outside;
mod pieces;
mod plans;
mod query;
mod query_modules;
mod query_schemas;
mod reopen;
mod resources;
mod run;
mod schema_cache;
mod schema_store;
mod schemas;
mod shelf;
mod slots;
mod stored_stream;
mod topn;
mod transaction;
mod transform;
mod turns;
mod txns;
mod update;
mod validation;
mod vars;
mod worker;

pub use backup::{BackupFile, BackupInfo, MOST_BACKUP_READ, ScheduledBackup};
pub use backup_check::{BackupCheck, BackupState};
pub use compact::CompactReport;
pub use disk_reserve::DEFAULT_DISK_RESERVE_BYTES;
pub use doc_cache::DEFAULT_DOCUMENT_CACHE_BYTES;
pub use error::{EngineError, ErrorCode, FILE_ERRORS, URDR_ERRORS, W3C_ERRORS};
pub use fetch::{SchemaStream, SchemaTls};
pub use format::{DATA_FORMAT_VERSION, RecordStep, UpgradeReport, UpgradeStep};
/// How much of each database's pages the engine keeps in memory unless
/// told otherwise: 1 GiB (decision `page-cache-size`). A bulk load builds
/// its value index all over the tree, so a cache smaller than the
/// database makes nearly every new entry a disk read.
pub const DEFAULT_CACHE_BYTES: u64 = 1 << 30;

pub use bulk::{BULK_IMPORT_BYTES, Bulk};
pub use fulltext::FullTextSpec;
pub use import::{
    COMPACT_AFTER_IMPORT_BYTES, Compaction, IMPORT_BINARY_EXTENSIONS, IMPORT_XML_EXTENSIONS,
    ImportFiles, ImportKind, ImportOptions, ImportReport, import_kind, import_kind_with,
    is_exist_contents,
};
pub use index_list::{CollectionIndexes, RangeIndexInfo};
pub use kept_limits::{MAX_QUERY_CORES, QueryCoresState};
pub use names::database_folder;
pub use openings::{OpenFolder, SandboxList};
pub use outline::SchemaDescription;
pub use query::{
    CancelToken, DocumentRef, ItemKind, OutputMethod, QueryLanguage, QueryLimits, QueryRequest,
    SerializedItem, Value, parse_timezone,
};
pub use resources::{ResourceInfo, ResourceKind, StoreMode, Version};
pub use schema_store::{CachedSchema, SchemaSiteList};
pub use transaction::Transaction;
pub use transform::{OutputDocument, TransformOutput, TransformRequest};
pub use txns::DEFAULT_IDLE_TIMEOUT;
pub use urdr_catalog::{CheckedIndex, IndexProblem, IndexReport};
pub use urdr_fulltext::{FullTextDef, Language as FullTextLanguage};
pub use urdr_index::{KeyField, KeyType};
pub use urdr_security::access::{AccessControl, Grant, Privilege, ServerPrivilege, UserInfo};
pub use urdr_security::sandbox::{AddedOpenings, Sandbox, SandboxConfig};
pub use urdr_security::schema_sites::{SchemaSites, SchemaSitesConfig};
pub use urdr_security::scram::ScramCredential;
/// The namespace of Urdr's own serialization parameters, which a request
/// names as `Q{urn:urdr:serialization}json-nodes` and `...json-arrays`.
pub use urdr_xml_serialize::URDR_SERIALIZATION_NAMESPACE;
pub use urdr_xml_validate::outline::{Outline, OutlineAttribute, OutlineElement, OutlineName};
/// Says how much stack the calling thread has, so that a query run on it
/// ([`Session::execute`] and the like evaluate on the caller's thread)
/// may nest function calls as deeply as that stack allows, and no deeper.
/// A thread that does not say so gets a count of 200 nested calls, which
/// needs up to 4.4 MiB of stack in a release build and 30 MiB in a debug
/// build. See `docs/query/evaluation.md`.
pub use urdr_xq_exec::set_thread_stack;
pub use validation::{
    IssueSeverity, SchemaLanguage, ValidationIssue, ValidationReport, ValidationStatus,
};

use std::path::{Path, PathBuf};
use std::sync::Arc;

use resources::{Resources, access_error};
use urdr_security::access::Action;
use urdr_security::scram::DEFAULT_ITERATIONS;

/// What [`Session::retrieve`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resource {
    /// An XML document, as UTF-8.
    Xml(Arc<[u8]>),
    /// A binary resource.
    Binary(Vec<u8>),
}

/// What a lookup found, as a [`Resource`]: an XML document serialized.
fn resource_of(found: resources::Found) -> Resource {
    match found {
        resources::Found::Xml(doc) => Resource::Xml(doc.to_xml().into_bytes().into()),
        resources::Found::Binary(data) => Resource::Binary(data),
    }
}

/// Settings an [`Engine`] opens its databases with
/// ([`Engine::open_with_options`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenOptions {
    /// Bytes of pages each database keeps in memory at most (decision
    /// `page-cache-size`); [`DEFAULT_CACHE_BYTES`] by default. Values
    /// below 512 KiB count as 512 KiB.
    pub cache_bytes: u64,
    /// Threads a full-text index build or a value index rebuild uses, the
    /// calling thread included; 0, the default, for as many as the
    /// machine runs at once, up to 8. The indexes come out the same
    /// whatever the number: fewer threads leave more CPU to queries while
    /// an index is built, more finish the build sooner.
    pub index_build_threads: usize,
    /// Bytes the documents read by the last requests may take, kept as
    /// trees so that the next request for the same content does not read
    /// them again (decision `document-cache`);
    /// [`DEFAULT_DOCUMENT_CACHE_BYTES`] by default, 0 to keep none. One
    /// size for all databases together.
    pub document_cache_bytes: u64,
    /// Free disk space the engine leaves (decision `disk-reserve`);
    /// [`DEFAULT_DISK_RESERVE_BYTES`] by default, 0 for none. With less
    /// free, requests that add data fail with `urdr:STOR0001`; reading,
    /// deleting, dropping and compacting go on.
    pub disk_reserve_bytes: u64,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            cache_bytes: DEFAULT_CACHE_BYTES,
            index_build_threads: 0,
            document_cache_bytes: DEFAULT_DOCUMENT_CACHE_BYTES,
            disk_reserve_bytes: DEFAULT_DISK_RESERVE_BYTES,
        }
    }
}

/// A database engine instance. Cheap to clone; clones share the data.
///
/// Each open database has a thread of its own. The threads stop, and the
/// database files close, when the last clone is dropped.
#[derive(Clone, Debug)]
pub struct Engine {
    resources: Arc<Resources>,
    /// Schemas on the web: the sites, the downloader and the kept copies.
    web: Arc<schemas::Web>,
    limits: QueryLimits,
    /// The cap on queries and transformations evaluating at once.
    running: Arc<slots::Slots>,
    implicit_timezone: i16,
    /// How long an open [`Transaction`] may go untouched.
    txn_idle: std::time::Duration,
}

impl Engine {
    /// Makes the backups and compactions that run end with an error, and
    /// later ones fail: for a server that shuts down, which would otherwise
    /// wait minutes for them. The databases are as they were, and nothing
    /// is left of the copies.
    pub fn end_copies(&self) {
        self.resources.end_copies();
    }

    /// Opens the engine whose databases live under `root`, creating the
    /// directory if needed. Every database in it is opened, and recovered
    /// if the last run crashed. One that cannot be opened does not keep the
    /// others from opening ([`Engine::unavailable_databases`]), unless it
    /// needs an upgrade. Only one engine may use a directory at a
    /// time: another, in this process or a different one, is refused with
    /// `urdr:STOR0001` before it touches a database, until every clone of
    /// the first is dropped or its process ends. `access` holds the users,
    /// roles and grants every operation is checked against.
    ///
    /// Each database keeps up to [`DEFAULT_CACHE_BYTES`] of pages in
    /// memory; [`open_with_cache`](Self::open_with_cache) chooses another
    /// size.
    pub fn open(root: impl AsRef<Path>, access: Arc<AccessControl>) -> Result<Self, EngineError> {
        Self::open_with_cache(root, access, DEFAULT_CACHE_BYTES)
    }

    /// [`open`](Self::open), with each database keeping up to
    /// `cache_bytes` of pages in memory (decision `page-cache-size`).
    /// Memory is taken only as pages are read, so a small database uses
    /// little of it. Values below 512 KiB count as 512 KiB.
    ///
    /// # Errors
    /// As for [`open`](Self::open).
    pub fn open_with_cache(
        root: impl AsRef<Path>,
        access: Arc<AccessControl>,
        cache_bytes: u64,
    ) -> Result<Self, EngineError> {
        Self::open_with_options(
            root,
            access,
            &OpenOptions {
                cache_bytes,
                ..OpenOptions::default()
            },
        )
    }

    /// [`open`](Self::open) with the settings in `options`, which apply to
    /// every database from the moment it opens, including the value
    /// indexes an open builds for an import a crash cut short.
    ///
    /// # Errors
    /// As for [`open`](Self::open).
    pub fn open_with_options(
        root: impl AsRef<Path>,
        access: Arc<AccessControl>,
        options: &OpenOptions,
    ) -> Result<Self, EngineError> {
        Ok(Self {
            resources: Arc::new(Resources::open(root.as_ref(), access, options)?),
            web: Arc::new(schemas::Web::new(root.as_ref(), SchemaSites::none(), None)),
            limits: QueryLimits::default(),
            running: Arc::default(),
            implicit_timezone: 0,
            txn_idle: txns::DEFAULT_IDLE_TIMEOUT,
        })
    }

    /// Brings every database under `root` to this build's data-format
    /// version ([`DATA_FORMAT_VERSION`], decision `format-upgrade`), one
    /// after another, and reports what it did. No engine may have `root`
    /// open meanwhile. With `backups`, the backups folder, each database
    /// that needs an upgrade is first backed up there, as
    /// [`Session::backup_database`] would. With `check`, nothing changes:
    /// the reports say what an upgrade would do.
    ///
    /// Each step copies the database with its records changed and swaps
    /// the copy in, so it needs free disk space for one more copy of the
    /// largest database, and a crash leaves each database whole, at the
    /// version before or after the step; running the upgrade again
    /// carries on.
    ///
    /// # Errors
    /// `urdr:STOR0002` for a database written by a newer build, or of a
    /// version this build has no steps from; `urdr:STOR0001` if the
    /// storage fails, or if an engine has `root` open. Databases before the
    /// one that failed stay upgraded.
    pub fn upgrade(
        root: impl AsRef<Path>,
        backups: Option<&Path>,
        cache_bytes: u64,
        check: bool,
    ) -> Result<Vec<UpgradeReport>, EngineError> {
        Self::upgrade_with(
            root,
            backups,
            cache_bytes,
            check,
            format::STEPS,
            DATA_FORMAT_VERSION,
        )
    }

    /// [`upgrade`](Self::upgrade) with other steps and another target
    /// version than this build's, for testing upgrade steps before they
    /// ship. A database upgraded past [`DATA_FORMAT_VERSION`] cannot be
    /// opened by this build.
    ///
    /// # Errors
    /// As for [`upgrade`](Self::upgrade).
    pub fn upgrade_with(
        root: impl AsRef<Path>,
        backups: Option<&Path>,
        cache_bytes: u64,
        check: bool,
        steps: &[UpgradeStep],
        target: u32,
    ) -> Result<Vec<UpgradeReport>, EngineError> {
        format::upgrade(&format::Plan {
            root: root.as_ref(),
            backups,
            cache_pages: resources::cache_pages(cache_bytes),
            check,
            steps,
            current: target,
        })
    }

    /// Sets what queries may reach outside the database: the folders,
    /// hosts and programs the server opens (architecture invariant 15).
    /// Without this call nothing is open, whatever the grants. Queries
    /// read files in the opened folders by `file:` URI, and fetch from the
    /// opened hosts by `https:` or `http:` URI (`fn:doc`,
    /// `fn:unparsed-text`, `fn:json-doc`); `https:` needs the TLS of
    /// [`Engine::with_schema_sites`]. Clones of this engine share the
    /// setting. The folders and hosts administrators opened before
    /// ([`Session::open_folder`], [`Session::open_host`]), kept under the
    /// engine's root, are opened again on top, those that still work.
    #[must_use]
    pub fn with_sandbox(self, sandbox: Sandbox) -> Self {
        let sandbox = openings::Openings::load(self.resources.root(), sandbox);
        self.resources.set_sandbox(sandbox);
        self
    }

    /// Sets the sites schemas may be downloaded from, and the download
    /// limits (package SA-08, decision `schema-sources`), and the TLS to
    /// download over, which must check certificates ([`SchemaTls`]; the
    /// server's is rustls with the system's roots). Without this call no
    /// schema is ever fetched. Downloaded copies are kept in the folder
    /// `#schemas` under the engine's root and reused until an
    /// administrator refreshes them ([`Session::refresh_schemas`]).
    /// Queries fetch `https:` addresses from the hosts the sandbox opens
    /// ([`Engine::with_sandbox`]) over the same TLS.
    #[must_use]
    pub fn with_schema_sites(mut self, sites: SchemaSites, tls: Arc<dyn SchemaTls>) -> Self {
        self.resources.set_tls(Arc::clone(&tls));
        self.web = Arc::new(schemas::Web::new(self.resources.root(), sites, Some(tls)));
        self
    }

    /// Keeps backups in `dir` (decision `database-backup`), creating it if
    /// needed and removing what interrupted backups left there. Without
    /// this call the engine makes no backups and restores none.
    ///
    /// # Errors
    /// `urdr:STOR0001` if `dir` cannot be created or cleaned, or if the
    /// engine already has a backups folder.
    pub fn with_backups(self, dir: impl Into<PathBuf>) -> Result<Self, EngineError> {
        let dir = dir.into();
        backup::clean(&dir)?;
        self.resources
            .backups
            .set(dir)
            .map_err(|_| resources::storage_error("the engine already has a backups folder"))?;
        Ok(self)
    }

    /// Backs up database `name` as the server's backup schedule does
    /// (decision `backup-schedule`), then deletes its oldest scheduled
    /// backups beyond the newest `keep` (0 keeps them all). Backups made by
    /// hand ([`Session::backup_database`]) are neither counted nor deleted.
    /// No user is checked: this is for the program that runs the engine,
    /// not for requests.
    ///
    /// # Errors
    /// `urdr:RES0001` if the database does not exist, `urdr:NIMP0001`
    /// without a backups folder, `urdr:STOR0001` if the storage failed;
    /// a failed backup leaves nothing behind, and deletes nothing.
    pub fn scheduled_backup(
        &self,
        name: &str,
        keep: usize,
    ) -> Result<ScheduledBackup, EngineError> {
        self.resources.scheduled_backup(name, keep)
    }

    /// Every database, by name, whatever any user may see: for the program
    /// that runs the engine, such as a backup schedule.
    #[must_use]
    pub fn database_names(&self) -> Vec<String> {
        self.resources.all_databases()
    }

    /// The databases that could not be opened, by name, each with the
    /// reason: for the log of the program that runs the engine. Requests to
    /// them fail with `urdr:STOR0001`, and one now and then tries to open
    /// the database again. They can be dropped, to restore a backup in
    /// their place.
    #[must_use]
    pub fn unavailable_databases(&self) -> Vec<(String, EngineError)> {
        self.resources.unavailable()
    }

    /// Every database by name, and whether it takes changes. One does not
    /// after its disk was full or failed, or when it cannot be opened: for
    /// monitoring. A request to it may open it again.
    #[must_use]
    pub fn writable_databases(&self) -> Vec<(String, bool)> {
        self.resources.writable()
    }

    /// Sets the memory and result-size limits every query runs under,
    /// whatever its request asks. Without this call there are none.
    ///
    /// [`QueryLimits::cores`] given here is the configuration's number:
    /// it holds, and an administrator cannot change it while the engine
    /// runs. Left `None`, the number an administrator set holds
    /// ([`Session::set_query_cores`], decision `kept-limits`).
    #[must_use]
    pub fn with_limits(mut self, limits: QueryLimits) -> Self {
        self.limits = limits;
        self
    }

    /// The limits a query that starts now runs under:
    /// [`Engine::with_limits`], with the threads an administrator set
    /// where the configuration named none.
    #[must_use]
    pub fn limits(&self) -> QueryLimits {
        QueryLimits {
            cores: self
                .limits
                .cores
                .or_else(|| self.resources.kept_limits.query_cores()),
            ..self.limits
        }
    }

    /// Lets the loops of all queries and transformations together start
    /// at most `threads` threads beside the one each runs on (decision
    /// `query-cores`); 0 for none, so that every query runs on one
    /// thread whatever [`QueryLimits::cores`] says. Without this call it
    /// is as many as the machine has cores. A query that finds none free
    /// does not wait: it runs its turns on the threads it has, with the
    /// same result. Clones of this engine share the count.
    ///
    /// A thread counts [`QueryLimits::memory`] as a query alone would,
    /// so all queries together could hold that limit once for each of
    /// them and once more for each of these threads; what they hold
    /// together is bounded by [`Engine::with_query_memory_budget`].
    #[must_use]
    pub fn with_query_helper_threads(self, threads: usize) -> Self {
        self.resources.set_helpers(threads);
        self
    }

    /// Lets all queries and transformations together hold at most
    /// `bytes` of memory at once, counted as each counts against its own
    /// [`QueryLimits::memory`] (decision `query-memory-budget`); `None`,
    /// the default, for no such limit. A query that needs memory when
    /// the others hold all of it stops with `urdr:LIMT0005`, and may be
    /// sent again: unlike `urdr:LIMT0001`, the query itself may fit.
    /// Queries that run now keep the budget they started with.
    #[must_use]
    pub fn with_query_memory_budget(self, bytes: Option<usize>) -> Self {
        self.resources.set_budget(bytes);
        self
    }

    /// The memory all queries together may hold, and what the queries
    /// that run now have taken of it: `None` for no such limit.
    #[must_use]
    pub fn query_memory_budget(&self) -> Option<(usize, usize, u64)> {
        self.resources
            .budget()
            .map(|b| (b.limit(), b.used(), b.refused()))
    }

    /// The threads the loops of all queries together may start beside
    /// their own, those in use included.
    #[must_use]
    pub fn query_helper_threads(&self) -> usize {
        self.resources.helper_threads()
    }

    /// Lets at most `max` queries and transformations evaluate at once,
    /// in all sessions together; 0, and the default, for no cap (security
    /// report M2). One beyond the cap waits for another to finish, and
    /// the wait counts against its time limit ([`QueryLimits::time`] and
    /// the request's own): one that runs out of time waiting fails with
    /// `urdr:TIME0001`. Queries in an open [`Transaction`] never wait,
    /// since queries in line may be waiting for what they hold. Sending
    /// results does not hold a place.
    #[must_use]
    pub fn with_max_running(mut self, max: usize) -> Self {
        self.running = Arc::new(slots::Slots::new(max));
        self
    }

    /// The cap on queries evaluating at once; 0 for none.
    #[must_use]
    pub fn max_running(&self) -> usize {
        self.running.max()
    }

    /// Sets the implicit timezone of queries that do not ask for their own
    /// ([`QueryRequest::implicit_timezone`]), in minutes east of UTC. Without
    /// this call it is UTC (decision `implicit-timezone`).
    ///
    /// # Errors
    /// `err:FODT0003` if `minutes` is more than 14 hours from UTC.
    pub fn with_implicit_timezone(mut self, minutes: i16) -> Result<Self, EngineError> {
        self.implicit_timezone = query::check_timezone(minutes)?;
        Ok(self)
    }

    /// The implicit timezone of queries that do not ask for their own, in
    /// minutes east of UTC.
    #[must_use]
    pub fn implicit_timezone(&self) -> i16 {
        self.implicit_timezone
    }

    /// Opens a session for an authenticated user.
    ///
    /// Authentication happens before this call (see `urdr-security`). Every
    /// operation of the session is checked against the user's grants in
    /// the storage access path (architecture invariant 14) and fails with
    /// `urdr:PERM0001` if they do not allow it.
    /// Rolls back a [`Transaction`] once nobody used it for `idle`
    /// ([`DEFAULT_IDLE_TIMEOUT`] unless set), so a client that went away
    /// cannot keep its database from being compacted or backed up, nor
    /// hold back the cleanup of old versions. Applies to transactions
    /// begun afterwards.
    #[must_use]
    pub fn with_transaction_timeout(mut self, idle: std::time::Duration) -> Self {
        self.txn_idle = idle;
        self
    }

    /// How long a [`Transaction`] may stay unused before it is rolled
    /// back (see [`Engine::with_transaction_timeout`]).
    #[must_use]
    pub fn transaction_timeout(&self) -> std::time::Duration {
        self.txn_idle
    }

    pub fn session(&self, user: &str) -> Session {
        Session {
            engine: self.clone(),
            user: user.to_owned(),
        }
    }
}

/// What [`Session::execute_update`] gives: the result items, serialized
/// one at a time as they are pulled, and how many stored documents the
/// query changed.
pub struct Executed {
    /// The result items.
    pub items: Box<dyn Iterator<Item = Result<SerializedItem, EngineError>> + Send>,
    /// How many stored documents the query changed.
    pub documents_changed: u64,
}

impl std::fmt::Debug for Executed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Executed")
            .field("documents_changed", &self.documents_changed)
            .finish_non_exhaustive()
    }
}

/// Operations on behalf of one user.
#[derive(Clone, Debug)]
pub struct Session {
    engine: Engine,
    user: String,
}

impl Session {
    /// Begins a [`Transaction`] on `database` that stays open across
    /// calls until it is committed or rolled back (U-05).
    ///
    /// # Errors
    /// `urdr:RES0001` if the database does not exist; a storage error,
    /// such as while the database is being backed up.
    pub fn begin(&self, database: &str) -> Result<Transaction, EngineError> {
        Transaction::begin(&self.engine, &self.user, database)
    }

    /// The user this session acts for.
    pub fn user(&self) -> &str {
        &self.user
    }

    /// Checks that this user's queries may use the file `path`, and
    /// returns it resolved: it needs the `files` grant, and the file must
    /// lie in a folder the server opens to queries and outside the
    /// server's own. `urdr:PERM0001` otherwise. Every query feature that
    /// reads or writes files must ask this first and use only the path it
    /// returns.
    pub fn sandbox_file(&self, path: &Path) -> Result<PathBuf, EngineError> {
        self.engine
            .resources
            .sandbox()
            .file(self.engine.resources.access(), &self.user, path)
            .map_err(access_error)
    }

    /// Checks that this user's queries may connect to `host` on `port`:
    /// the `network` grant and a host the server opens. `urdr:PERM0001`
    /// otherwise.
    pub fn sandbox_host(&self, host: &str, port: u16) -> Result<(), EngineError> {
        self.engine
            .resources
            .sandbox()
            .host(self.engine.resources.access(), &self.user, host, port)
            .map_err(access_error)
    }

    /// Checks that this user's queries may run `program`, and returns its
    /// resolved path: the `processes` grant and a program the server
    /// opens. `urdr:PERM0001` otherwise.
    pub fn sandbox_program(&self, program: &Path) -> Result<PathBuf, EngineError> {
        self.engine
            .resources
            .sandbox()
            .program(self.engine.resources.access(), &self.user, program)
            .map_err(access_error)
    }

    /// Creates a database. `urdr:RES0002` if it exists. A creator who
    /// could not otherwise manage it gets `manage` on it as a grant of
    /// their own (decision 49).
    pub fn create_database(&self, name: &str) -> Result<(), EngineError> {
        self.engine.resources.create_database(&self.user, name)
    }

    /// Drops a database with everything in it. `urdr:RES0001` if missing.
    pub fn drop_database(&self, name: &str) -> Result<(), EngineError> {
        self.engine.resources.drop_database(&self.user, name)
    }

    /// Creates a collection; its parent collection must exist.
    pub fn create_collection(&self, database: &str, path: &str) -> Result<(), EngineError> {
        self.engine
            .resources
            .create_collection(&self.user, database, path)
    }

    /// Declares range index `name` on `collection`: the nodes of `target`
    /// (a path from the document node such as `//entry`, made of child,
    /// attribute and `//` steps with name tests), keyed by `fields`. The
    /// index is built for the documents already stored, and kept up to
    /// date as documents change. Queries use it where its answer is exact
    /// (decision 56).
    ///
    /// # Errors
    /// `urdr:INDX0001` if the target or a key expression is invalid, or a
    /// key expression fails on a stored document; `urdr:RES0002` if the
    /// name is taken.
    pub fn create_index(
        &self,
        database: &str,
        collection: &str,
        name: &str,
        target: &str,
        fields: Vec<KeyField>,
    ) -> Result<(), EngineError> {
        let target =
            keys::target_steps(target).map_err(|e| EngineError::new(ErrorCode::INDX0001, e))?;
        self.engine.resources.create_index(
            &self.user,
            database,
            collection,
            name,
            urdr_index::RangeIndexDef { target, fields },
        )
    }

    /// Declares full-text index `name` on `collection` (FT-02): the units
    /// and reading rules of `def`. The index is built for the documents
    /// already stored and kept up to date as documents change. Queries
    /// use it for `ft:search` over its unit paths from
    /// `collection("db/c")` or `doc("db/c/d")` (FT-03).
    ///
    /// # Errors
    /// `urdr:INDX0001` if `def` has no unit path or does not fit when
    /// stored; `urdr:RES0002` if the name is taken.
    pub fn create_fulltext_index(
        &self,
        database: &str,
        collection: &str,
        name: &str,
        def: FullTextDef,
    ) -> Result<(), EngineError> {
        self.engine
            .resources
            .create_fulltext_index(&self.user, database, collection, name, def)
    }

    /// Drops full-text index `name` of `collection`.
    pub fn drop_fulltext_index(
        &self,
        database: &str,
        collection: &str,
        name: &str,
    ) -> Result<(), EngineError> {
        self.engine
            .resources
            .drop_fulltext_index(&self.user, database, collection, name)
    }

    /// Drops range index `name` of `collection`.
    pub fn drop_index(
        &self,
        database: &str,
        collection: &str,
        name: &str,
    ) -> Result<(), EngineError> {
        self.engine
            .resources
            .drop_index(&self.user, database, collection, name)
    }

    /// Drops a collection with everything in it.
    pub fn drop_collection(&self, database: &str, path: &str) -> Result<(), EngineError> {
        self.engine
            .resources
            .drop_collection(&self.user, database, path)
    }

    /// Stores an XML document, after checking that it is well-formed under
    /// the parser's security limits (`urdr:DOC0001` otherwise). Replacing
    /// a document is atomic: queries see the old one or the new one.
    ///
    /// Returns the document's new [`Version`].
    pub fn store_document(
        &self,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
    ) -> Result<Version, EngineError> {
        self.engine
            .resources
            .store_document(&self.user, database, path, mode, data, None)
    }

    /// Like [`Session::store_document`], but with `expected` only if the
    /// document at `path` is still at that version: nobody stored,
    /// deleted or created it since the version was read. Otherwise fails
    /// with `urdr:RES0004` and stores nothing (decision
    /// `conditional-store`). `mode` is checked first, so
    /// [`StoreMode::Create`] still fails with `urdr:RES0002` and
    /// [`StoreMode::Replace`] with `urdr:RES0001`. With `expected` `None`,
    /// the same as [`Session::store_document`].
    pub fn store_document_if(
        &self,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.engine
            .resources
            .store_document(&self.user, database, path, mode, data, expected)
    }

    /// A stored document as UTF-8 XML, as stored in the sense of
    /// architecture invariant 21: canonical-equal to what was stored, with
    /// the XML declaration, comments, processing instructions, entity
    /// references, CDATA sections and the document type declaration as
    /// written. Only whitespace the parser does not report (inside tags,
    /// and between top-level nodes) may differ.
    pub fn retrieve_document(&self, database: &str, path: &str) -> Result<Arc<[u8]>, EngineError> {
        let doc = self.engine.resources.document(&self.user, database, path)?;
        Ok(doc.to_xml().into_bytes().into())
    }

    /// Checks `data` against XML Schema as the document `path` of
    /// `database` would be stored, without storing it (decision
    /// `validate-request`). The schema is `schema`, a path such as
    /// `/archive/letters.xsd` or one relative to `path`; or, when it is
    /// empty, the one the document's location hints name. Needs `read` on
    /// `path`'s collection and on the schema documents.
    ///
    /// # Errors
    /// `urdr:DOC0001` if `data` is not well-formed; `urdr:SCHM0001` if the
    /// schema is not a usable schema; `urdr:PERM0001` without `read`;
    /// `urdr:RES0003` for a path that names no collection. A schema that
    /// is not named or not found is not an error: the report says so.
    pub fn validate(
        &self,
        database: &str,
        path: &str,
        data: &[u8],
        schema: &str,
    ) -> Result<ValidationReport, EngineError> {
        self.validate_with(database, path, data, schema, false)
    }

    /// [`Session::validate`], downloading schemas on plain `http:` from
    /// listed sites when `plain_http` (decision `schema-sources`). Pass it
    /// only when the user agreed after being told that such a download
    /// can be read and changed on the way, and that the copy is then used
    /// by everyone. Without it, a plain `http:` schema nobody downloaded
    /// before is listed in [`ValidationReport::http_schemas`] instead.
    ///
    /// # Errors
    /// As [`Session::validate`].
    pub fn validate_with(
        &self,
        database: &str,
        path: &str,
        data: &[u8],
        schema: &str,
        plain_http: bool,
    ) -> Result<ValidationReport, EngineError> {
        validation::validate(
            schemas::Sources::new(&self.engine.resources, &self.engine.web, &self.user)
                .allowing_http(plain_http)
                .fingerprinting(),
            database,
            path,
            data,
            schema,
        )
    }

    /// The schema of `data`, the document at `path` of `database` as it
    /// would be stored, as an outline for an editor's suggestions (ST-11,
    /// decision `describe-schema`): `schema` names it (a path, relative to
    /// the document or `/database/…`, or an `https:` address), or, when
    /// empty, the text's location hints do, as for [`Session::validate`].
    /// XML Schema and RELAX NG in XML syntax are read.
    ///
    /// # Errors
    /// `urdr:DOC0001` if `data` is not well-formed; `urdr:SCHM0001` if the
    /// schema is not a usable schema; `urdr:PERM0001` without `read` on
    /// the document's collection or a schema, or for a web schema on a
    /// site the administrator does not list; `urdr:RES0003` for a path
    /// that names no collection. A schema that is not named or not found
    /// is not an error: the description says so.
    pub fn describe_schema(
        &self,
        database: &str,
        path: &str,
        data: &[u8],
        schema: &str,
    ) -> Result<SchemaDescription, EngineError> {
        self.describe_schema_with(database, path, data, schema, false)
    }

    /// [`Session::describe_schema`], downloading schemas on plain `http:`
    /// when the user agreed, as for [`Session::validate_with`].
    ///
    /// # Errors
    /// As [`Session::describe_schema`].
    pub fn describe_schema_with(
        &self,
        database: &str,
        path: &str,
        data: &[u8],
        schema: &str,
        plain_http: bool,
    ) -> Result<SchemaDescription, EngineError> {
        outline::describe(
            schemas::Sources::new(&self.engine.resources, &self.engine.web, &self.user)
                .allowing_http(plain_http),
            database,
            path,
            data,
            schema,
        )
    }

    /// The schemas the server keeps copies of, downloaded from the web
    /// (package SA-08), by address. Any user may list them: they are
    /// copies of public documents.
    ///
    /// # Errors
    /// `urdr:STOR0001` if the store cannot be read.
    pub fn schema_copies(&self) -> Result<Vec<CachedSchema>, EngineError> {
        self.engine.web.store.list()
    }

    /// Downloads the schemas at `urls` again, or every kept one when
    /// `urls` is empty, and replaces the copies. A copy whose download
    /// fails stays as it was, and the refresh stops there. Only an
    /// administrator may refresh.
    ///
    /// # Errors
    /// `urdr:PERM0001` for a user who is not an administrator, or an
    /// address the server's list of schema sites does not allow;
    /// `urdr:SCHM0001` if a download fails.
    pub fn refresh_schemas(&self, urls: &[String]) -> Result<Vec<CachedSchema>, EngineError> {
        self.admin_only("refresh downloaded schemas")?;
        let web = &self.engine.web;
        web.store.refresh(&web.fetcher, urls)
    }

    /// Removes the server's copy of the schema at `url`; the next use
    /// downloads it again. Only an administrator may.
    ///
    /// # Errors
    /// `urdr:PERM0001` for a user who is not an administrator;
    /// `urdr:RES0001` if there is no copy.
    pub fn forget_schema(&self, url: &str) -> Result<(), EngineError> {
        self.admin_only("remove downloaded schemas")?;
        self.engine.web.store.remove(url)
    }

    /// The sites schemas may be downloaded from: those of the server's
    /// configuration, which only it can change, and those administrators
    /// added. Any user may list them, so a message can say whom to ask.
    pub fn schema_sites(&self) -> SchemaSiteList {
        self.engine.web.sites()
    }

    /// Adds a site schemas may be downloaded from, a pattern such as
    /// `tei-c.org` or `*.example.org` (with `:PORT` if needed). The
    /// server keeps it, and it applies at once, to every user and client.
    /// Internal network addresses stay refused whatever the list says.
    /// Only an administrator may.
    ///
    /// # Errors
    /// `urdr:PERM0001` for a user who is not an administrator;
    /// `urdr:RES0003` for a malformed pattern; `urdr:STOR0001` if the
    /// list cannot be saved, and then nothing changes.
    pub fn add_schema_site(&self, pattern: &str) -> Result<SchemaSiteList, EngineError> {
        self.admin_only("change the schema sites")?;
        self.engine.web.add_site(pattern)
    }

    /// Removes a site an administrator added. Copies kept from it are no
    /// longer used. Only an administrator may.
    ///
    /// # Errors
    /// `urdr:PERM0001` for a user who is not an administrator, or a site
    /// from the server's configuration; `urdr:RES0001` for a site not on
    /// the list.
    pub fn remove_schema_site(&self, pattern: &str) -> Result<SchemaSiteList, EngineError> {
        self.admin_only("change the schema sites")?;
        self.engine.web.remove_site(pattern)
    }

    /// What is open to queries: the folders and hosts of the server's
    /// configuration and those administrators added. An administrator
    /// sees everything, with the folder roots; a user with the `files`
    /// grant sees the folders, one with `network` the hosts, since those
    /// are what they may use. Anyone else gets empty lists.
    #[must_use]
    pub fn sandbox(&self) -> SandboxList {
        let mut list = openings::list(&self.engine.resources.sandbox());
        let access = self.engine.resources.access();
        if access.is_admin(&self.user) {
            return list;
        }
        let holds = |p: ServerPrivilege| access.check(&self.user, &Action::Capability(p)).is_ok();
        list.folder_roots.clear();
        if !holds(ServerPrivilege::Files) {
            list.fixed_folders.clear();
            list.added_folders.clear();
        }
        if !holds(ServerPrivilege::Network) {
            list.fixed_hosts.clear();
            list.added_hosts.clear();
        }
        list
    }

    /// Opens the folder `path` to queries, for reading, or for writing too
    /// with `writable`; opening one already added changes whether it is
    /// writable. It must exist and lie under one of the server's folder
    /// roots (`--allow-folder-root`). The server keeps it, and it applies
    /// at once. Only an administrator may.
    ///
    /// # Errors
    /// `urdr:PERM0001` for a user who is not an administrator;
    /// `urdr:RES0003` for a folder that does not exist or lies outside
    /// every folder root; `urdr:STOR0001` if the list cannot be saved,
    /// and then nothing changes.
    pub fn open_folder(&self, path: &Path, writable: bool) -> Result<SandboxList, EngineError> {
        self.admin_only("open folders to queries")?;
        self.change_openings(|s, a| openings::add_folder(s, a, path, writable))
    }

    /// Closes a folder an administrator opened. Only an administrator may.
    ///
    /// # Errors
    /// `urdr:PERM0001` for a user who is not an administrator, or a folder
    /// of the server's configuration; `urdr:RES0001` for a folder not open.
    pub fn close_folder(&self, path: &Path) -> Result<SandboxList, EngineError> {
        self.admin_only("close folders to queries")?;
        self.change_openings(|s, a| openings::remove_folder(s, a, path))
    }

    /// Opens a host to queries: a pattern as for `--allow-host`, such as
    /// `example.org`, `*.example.org` or `http://intranet:8080`. The
    /// server keeps it, and it applies at once. Only an administrator may.
    ///
    /// # Errors
    /// `urdr:PERM0001` for a user who is not an administrator;
    /// `urdr:RES0003` for a malformed pattern; `urdr:STOR0001` if the
    /// list cannot be saved.
    pub fn open_host(&self, pattern: &str) -> Result<SandboxList, EngineError> {
        self.admin_only("open hosts to queries")?;
        self.change_openings(|s, a| openings::add_host(s, a, pattern))
    }

    /// Closes a host an administrator opened. Only an administrator may.
    ///
    /// # Errors
    /// `urdr:PERM0001` for a user who is not an administrator, or a host
    /// of the server's configuration; `urdr:RES0001` for a host not open.
    pub fn close_host(&self, pattern: &str) -> Result<SandboxList, EngineError> {
        self.admin_only("close hosts to queries")?;
        self.change_openings(|s, a| openings::remove_host(s, a, pattern))
    }

    fn change_openings(
        &self,
        change: impl FnOnce(&Sandbox, &mut AddedOpenings) -> Result<(), EngineError>,
    ) -> Result<SandboxList, EngineError> {
        let resources = &self.engine.resources;
        resources.openings.change(resources, change)?;
        Ok(openings::list(&resources.sandbox()))
    }

    /// The most threads one query or transformation may use (decision
    /// `query-cores`), and where the number comes from: the server's
    /// configuration, an administrator, or the default. Only an
    /// administrator may ask.
    ///
    /// # Errors
    /// `urdr:PERM0001` for a user who is not an administrator.
    pub fn query_cores(&self) -> Result<QueryCoresState, EngineError> {
        self.admin_only("read the server's limits")?;
        Ok(self.query_cores_state())
    }

    /// Sets the most threads one query or transformation may use to
    /// `cores`, at most [`MAX_QUERY_CORES`], or forgets the number set
    /// before with `None` (decision `kept-limits`). The server keeps the
    /// number, and it holds for every request that starts from now on.
    /// A number of the server's configuration holds over it, and while
    /// there is one, none can be set here. Only an administrator may.
    ///
    /// The count of threads for all queries together
    /// ([`Engine::with_query_helper_threads`]) is not changed, so what
    /// all queries can hold together stays as the configuration has it.
    ///
    /// # Errors
    /// `urdr:PERM0001` for a user who is not an administrator, or where
    /// the configuration names a number; `urdr:RES0003` for more than
    /// [`MAX_QUERY_CORES`]; `urdr:STOR0001` if the number cannot be
    /// saved, and then nothing changes.
    pub fn set_query_cores(
        &self,
        cores: Option<std::num::NonZeroUsize>,
    ) -> Result<QueryCoresState, EngineError> {
        self.admin_only("change the server's limits")?;
        if cores.is_some() && self.engine.limits.cores.is_some() {
            return Err(EngineError::new(
                ErrorCode::PERM0001,
                "the threads a query may use are set in the server's configuration \
                 ([limits] query_cores or --max-query-cores) and can only be changed there",
            ));
        }
        let resources = &self.engine.resources;
        resources
            .kept_limits
            .set_query_cores(resources.root(), cores)?;
        Ok(self.query_cores_state())
    }

    fn query_cores_state(&self) -> QueryCoresState {
        let threads = |n: Option<std::num::NonZeroUsize>| n.map_or(1, std::num::NonZeroUsize::get);
        QueryCoresState {
            in_force: threads(self.engine.limits().threads()),
            configured: self.engine.limits.cores,
            kept: self.engine.resources.kept_limits.query_cores(),
            default: threads(urdr_xq_exec::default_cores()),
            most: MAX_QUERY_CORES,
        }
    }

    fn admin_only(&self, what: &str) -> Result<(), EngineError> {
        if self.engine.resources.access().is_admin(&self.user) {
            Ok(())
        } else {
            Err(EngineError::new(
                ErrorCode::PERM0001,
                format!("only an administrator may {what}"),
            ))
        }
    }

    /// Like [`Session::retrieve_document`], with the document's version,
    /// read in the same snapshot, for a later
    /// [`Session::store_document_if`].
    pub fn retrieve_document_versioned(
        &self,
        database: &str,
        path: &str,
    ) -> Result<(Arc<[u8]>, Version), EngineError> {
        match self.retrieve_versioned(database, path)? {
            (Resource::Xml(data), version) => Ok((data, version)),
            (Resource::Binary(_), _) => Err(EngineError::new(
                ErrorCode::RES0001,
                format!("{path:?} is a binary resource, not an XML document"),
            )),
        }
    }

    /// Stores a binary resource: any bytes, kept exactly as given
    /// (architecture invariant 7). Binary resources and XML documents
    /// share one name space in a collection, so storing either replaces
    /// the other in [`StoreMode::Upsert`] and [`StoreMode::Replace`].
    /// Queries do not see binary resources yet.
    /// Returns its new [`Version`].
    pub fn store_binary(
        &self,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
    ) -> Result<Version, EngineError> {
        self.engine
            .resources
            .store_binary(&self.user, database, path, mode, data, None)
    }

    /// Like [`Session::store_binary`], with the version check of
    /// [`Session::store_document_if`].
    pub fn store_binary_if(
        &self,
        database: &str,
        path: &str,
        mode: StoreMode,
        data: Vec<u8>,
        expected: Option<&Version>,
    ) -> Result<Version, EngineError> {
        self.engine
            .resources
            .store_binary(&self.user, database, path, mode, data, expected)
    }

    /// A stored XML document, as [`Session::retrieve_document`] gives it,
    /// or a binary resource, as stored.
    pub fn retrieve(&self, database: &str, path: &str) -> Result<Resource, EngineError> {
        Ok(self.retrieve_versioned(database, path)?.0)
    }

    /// Like [`Session::retrieve`], with the version of what it returns,
    /// for a later [`Session::store_document_if`].
    pub fn retrieve_versioned(
        &self,
        database: &str,
        path: &str,
    ) -> Result<(Resource, Version), EngineError> {
        let (found, version) = self.engine.resources.resource(&self.user, database, path)?;
        Ok((resource_of(found), version))
    }

    /// The databases this user can see, by name: those they may drop, or
    /// read at least one collection of.
    pub fn databases(&self) -> Result<Vec<String>, EngineError> {
        self.engine.resources.databases(&self.user)
    }

    /// The paths of the collections in `database` this user may read, in
    /// order, each collection before those inside it. `urdr:PERM0001` if
    /// the user may neither manage the database nor read any collection in
    /// it, whether or not it exists; otherwise `urdr:RES0001` if it does
    /// not exist.
    pub fn collections(&self, database: &str) -> Result<Vec<String>, EngineError> {
        self.engine.resources.collections(&self.user, database)
    }

    /// The XML documents and binary resources directly in `collection`, by
    /// name; not those of the collections inside it. Needs read access.
    pub fn list(&self, database: &str, collection: &str) -> Result<Vec<ResourceInfo>, EngineError> {
        self.engine
            .resources
            .contents(&self.user, database, collection)
    }

    /// Deletes an XML document or binary resource. `urdr:RES0001` if
    /// missing.
    pub fn delete_document(&self, database: &str, path: &str) -> Result<(), EngineError> {
        self.engine
            .resources
            .delete_document(&self.user, database, path, None)
    }

    /// Like [`Session::delete_document`], but with `expected` only if the
    /// document is still at that version; `urdr:RES0004` otherwise,
    /// also when it no longer exists.
    pub fn delete_document_if(
        &self,
        database: &str,
        path: &str,
        expected: Option<&Version>,
    ) -> Result<(), EngineError> {
        self.engine
            .resources
            .delete_document(&self.user, database, path, expected)
    }

    /// Runs a query and returns its result items one at a time, each
    /// serialized on its own with the requested output method.
    ///
    /// The query sees the document named by [`QueryRequest::context`] as
    /// its initial context item, and [`QueryRequest::variables`] as the
    /// values of its external variables: an XQuery query declares them
    /// with `declare variable $name external;`, an XPath query uses them
    /// directly. Constructs the evaluator does not support yet fail with
    /// `urdr:NIMP0001`.
    ///
    /// An XQuery query may update stored documents with the XQuery Update
    /// Facility (U-04): the changes are saved, all or nothing, before the
    /// first item is returned. [`Session::execute_update`] also says how
    /// many documents changed.
    pub fn execute(
        &self,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<Box<dyn Iterator<Item = Result<SerializedItem, EngineError>> + Send>, EngineError>
    {
        self.execute_update(request, cancel).map(|e| e.items)
    }

    /// Runs a query like [`Session::execute`], and also reports how many
    /// stored documents it changed (U-04).
    ///
    /// An updating query reads one snapshot and works out its changes
    /// there, beside other work on the database. Its changes are then
    /// saved in one transaction: every changed document becomes a new
    /// version, with a new version token, whose untouched nodes keep their
    /// node IDs, and its indexes change with it.
    ///
    /// # Errors
    /// As for [`Session::execute`], and: `urdr:PERM0001` without `write`
    /// on a changed document's collection; `urdr:TXN0001` if someone else
    /// changed one of the documents after the query read it (nothing is
    /// changed, and the query can be run again); `urdr:TXN0002` for
    /// changes in more than one database; `urdr:UPD0001` when it names
    /// one document in two of `fn:put`, `urdr:delete-document` and
    /// `urdr:rename-document`.
    pub fn execute_update(
        &self,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<Executed, EngineError> {
        let (items, documents_changed) = run::execute(
            &self.engine.resources,
            &self.engine.web,
            &self.user,
            request,
            self.engine.limits(),
            self.engine.implicit_timezone,
            cancel,
            run::Place::Line(&self.engine.running),
        )?;
        Ok(Executed {
            items,
            documents_changed,
        })
    }

    /// Runs a query like [`Session::execute_update`], and serializes its
    /// whole result as one document, as Serialization 3.1 serializes a
    /// query's output (decision `http-scope`): with the output method and
    /// parameters the query declares (`declare option output:method
    /// "html"`), or the request's, which win. Unlike the items of
    /// [`Session::execute`], adjacent atomic values are joined by a space
    /// (or `item-separator`) and the document is encoded as `encoding`
    /// says. The [`OutputDocument`] has an empty `href`, and the media
    /// type from `output:media-type` or the method's usual one. Also
    /// returns how many stored documents the query changed.
    ///
    /// # Errors
    /// As for [`Session::execute_update`]; a serialization error such as
    /// `err:SENR0001`; `urdr:LIMT0002` if the document is larger than the
    /// engine's result-size limit.
    pub fn execute_document(
        &self,
        request: &QueryRequest,
        cancel: &CancelToken,
    ) -> Result<(OutputDocument, u64), EngineError> {
        run::execute_document(
            &self.engine.resources,
            &self.engine.web,
            &self.user,
            request,
            self.engine.limits(),
            self.engine.implicit_timezone,
            cancel,
            run::Place::Line(&self.engine.running),
        )
    }

    /// Runs an XSLT stylesheet (decision `transform-request`): the stored
    /// stylesheet [`TransformRequest::stylesheet`], or the text sent with
    /// the request as if stored there, over the source document, with
    /// the request's stylesheet parameters. Returns the principal result
    /// and the result documents of `xsl:result-document`, serialized as
    /// the stylesheet's output definitions say; nothing is stored.
    ///
    /// `xsl:import`, `xsl:include` and relative `fn:doc` URIs resolve
    /// against the stylesheet's path; `/database/path` names a document of
    /// any database. Needs `read` on the stylesheet, its modules and the
    /// source document. Runs under the engine's limits and
    /// [`TransformRequest::timeout_ms`], like a query.
    ///
    /// # Errors
    /// Static and dynamic XSLT errors with their W3C codes (`XTSE0010`,
    /// `XTDE0050`...), with the place in the stylesheet in the message;
    /// `urdr:DOC0001` for a source text that is not well-formed;
    /// `urdr:RES0001` for a missing document; `urdr:PERM0001` without
    /// `read`; `urdr:TIME0001`, `urdr:CANC0001`, `urdr:LIMT0001` and
    /// `urdr:LIMT0002` as for queries.
    pub fn transform(
        &self,
        request: &TransformRequest,
        cancel: &CancelToken,
    ) -> Result<TransformOutput, EngineError> {
        self.transform_with_messages(request, cancel, &mut Vec::new())
    }

    /// Runs a stylesheet as [`transform`](Self::transform) does, and adds
    /// the texts of its messages to `messages`: those of `xsl:message`
    /// and of failed `xsl:assert` instructions, in the order they were
    /// made, also when the transformation then fails. Each is the
    /// message's document serialized as XML without a declaration.
    /// Messages count toward the result size limit; those past it are
    /// left out.
    ///
    /// # Errors
    /// As for [`transform`](Self::transform).
    pub fn transform_with_messages(
        &self,
        request: &TransformRequest,
        cancel: &CancelToken,
        messages: &mut Vec<String>,
    ) -> Result<TransformOutput, EngineError> {
        transform::transform(
            &self.engine.resources,
            &self.user,
            request,
            self.engine.limits(),
            &self.engine.running,
            cancel,
            messages,
        )
    }

    /// The plan `request` would run with, as indented text, one operator
    /// per line, without running it (decision 58). It shows the indexes
    /// the query would use with its context document's collection. The
    /// text is for people and may change between versions. Needs the same
    /// read access as running the query; output options are ignored.
    pub fn explain(&self, request: &QueryRequest) -> Result<String, EngineError> {
        run::explain(
            &self.engine.resources,
            &self.engine.web,
            &self.user,
            request,
        )
    }

    fn manage_users(&self) -> Result<&AccessControl, EngineError> {
        let access = self.engine.resources.access();
        access
            .check(&self.user, &Action::ManageUsers)
            .map_err(access_error)?;
        Ok(access)
    }

    /// Creates a user with `password` and no roles. Needs `manage-users`.
    pub fn create_user(&self, name: &str, password: &str) -> Result<(), EngineError> {
        self.manage_users()?;
        self.create_user_with_credential(name, &credential(password)?)
    }

    /// Creates a user from a SCRAM credential the client derived, so the
    /// password never reaches the server (decision 50). Needs
    /// `manage-users`.
    pub fn create_user_with_credential(
        &self,
        name: &str,
        credential: &ScramCredential,
    ) -> Result<(), EngineError> {
        self.manage_users()?
            .create_user(name, credential)
            .map_err(access_error)
    }

    /// Changes a user's password. Users may change their own; changing
    /// another's needs `manage-users` and every privilege that user has.
    pub fn set_password(&self, name: &str, password: &str) -> Result<(), EngineError> {
        self.may_set_credential(name)?;
        self.set_credential(name, &credential(password)?)
    }

    /// Replaces a user's credential with one the client derived (decision
    /// 50). Users may change their own; changing another's needs
    /// `manage-users` and every privilege that user has.
    pub fn set_credential(
        &self,
        name: &str,
        credential: &ScramCredential,
    ) -> Result<(), EngineError> {
        self.may_set_credential(name)?
            .set_credential(name, credential)
            .map_err(access_error)
    }

    fn may_set_credential(&self, name: &str) -> Result<&AccessControl, EngineError> {
        if name == self.user {
            Ok(self.engine.resources.access())
        } else {
            self.manage_user(name)
        }
    }

    /// Checks `manage-users`, and that the session's user holds every
    /// privilege `name` has: taking over or removing a more privileged
    /// account would be a way to more privileges (decision 76).
    fn manage_user(&self, name: &str) -> Result<&AccessControl, EngineError> {
        let access = self.manage_users()?;
        if access.holds_all_of_user(&self.user, name) {
            Ok(access)
        } else {
            Err(denied(format!(
                "user {} may not manage user {name}, who has privileges {} lacks",
                self.user, self.user
            )))
        }
    }

    /// Checks `manage-users`, and that the session's user holds `grant`
    /// (decision 76).
    fn hand_out(&self, grant: &Grant) -> Result<&AccessControl, EngineError> {
        let access = self.manage_users()?;
        if access.holds(&self.user, grant) {
            Ok(access)
        } else {
            Err(denied(format!(
                "user {} may not grant {grant}, which they do not hold",
                self.user
            )))
        }
    }

    /// Drops a user. Needs `manage-users` and every privilege the user
    /// has.
    pub fn drop_user(&self, name: &str) -> Result<(), EngineError> {
        self.manage_user(name)?
            .drop_user(name)
            .map_err(access_error)
    }

    /// Creates a role with no grants. Needs `manage-users`.
    pub fn create_role(&self, name: &str) -> Result<(), EngineError> {
        self.manage_users()?.create_role(name).map_err(access_error)
    }

    /// Drops a role, taking it from every user. Needs `manage-users`.
    pub fn drop_role(&self, name: &str) -> Result<(), EngineError> {
        self.manage_users()?.drop_role(name).map_err(access_error)
    }

    /// Gives a user a role. Needs `manage-users` and every grant of the
    /// role; only administrators may give the `admin` role.
    pub fn add_role(&self, user: &str, role: &str) -> Result<(), EngineError> {
        let access = self.manage_users()?;
        if !access.holds_all_of_role(&self.user, role) {
            return Err(denied(format!(
                "user {} may not give role {role}, which has privileges {} lacks",
                self.user, self.user
            )));
        }
        access.add_role(user, role).map_err(access_error)
    }

    /// Takes a role from a user. Needs `manage-users`.
    pub fn remove_role(&self, user: &str, role: &str) -> Result<(), EngineError> {
        self.manage_users()?
            .remove_role(user, role)
            .map_err(access_error)
    }

    /// Adds a grant to a role. Needs `manage-users` and the grant itself.
    pub fn grant(&self, role: &str, grant: Grant) -> Result<(), EngineError> {
        self.hand_out(&grant)?
            .grant(role, grant)
            .map_err(access_error)
    }

    /// Removes a grant from a role. Needs `manage-users`.
    pub fn revoke(&self, role: &str, grant: &Grant) -> Result<(), EngineError> {
        self.manage_users()?
            .revoke(role, grant)
            .map_err(access_error)
    }

    /// Gives a user a grant of their own, outside any role. Needs
    /// `manage-users` and the grant itself.
    pub fn grant_user(&self, user: &str, grant: Grant) -> Result<(), EngineError> {
        self.hand_out(&grant)?
            .grant_user(user, grant)
            .map_err(access_error)
    }

    /// Removes a grant of a user's own, such as the `manage` they got by
    /// creating a database. Needs `manage-users`.
    pub fn revoke_user(&self, user: &str, grant: &Grant) -> Result<(), EngineError> {
        self.manage_users()?
            .revoke_user(user, grant)
            .map_err(access_error)
    }

    /// Every user with their roles and own grants. Needs `manage-users`.
    pub fn users(&self) -> Result<Vec<UserInfo>, EngineError> {
        Ok(self.manage_users()?.users())
    }

    /// Every role with its grants. Needs `manage-users`.
    pub fn roles(&self) -> Result<Vec<(String, Vec<Grant>)>, EngineError> {
        Ok(self.manage_users()?.roles())
    }

    /// The caller's own roles, and every grant that applies to them: their
    /// own and their roles', each once, in order. Needs nothing. The
    /// built-in `admin` role allows everything and holds no grants.
    pub fn privileges(&self) -> (Vec<String>, Vec<Grant>) {
        let access = self.engine.resources.access();
        let Some(me) = access.users().into_iter().find(|u| u.name == self.user) else {
            return (Vec::new(), Vec::new());
        };
        let mut grants: std::collections::BTreeSet<Grant> = me.grants.into_iter().collect();
        for (role, role_grants) in access.roles() {
            if me.roles.contains(&role) {
                grants.extend(role_grants);
            }
        }
        (me.roles, grants.into_iter().collect())
    }
}

/// A refusal (`urdr:PERM0001`).
fn denied(message: String) -> EngineError {
    access_error(urdr_security::access::AccessError::Denied(message))
}

/// The SCRAM credential for a new password, which must have at least
/// [`urdr_security::users::MIN_PASSWORD_LEN`] characters.
fn credential(password: &str) -> Result<ScramCredential, EngineError> {
    if password.chars().count() < urdr_security::users::MIN_PASSWORD_LEN {
        return Err(EngineError::new(
            ErrorCode::RES0003,
            format!(
                "a password needs at least {} characters",
                urdr_security::users::MIN_PASSWORD_LEN
            ),
        ));
    }
    ScramCredential::new(password, DEFAULT_ITERATIONS)
        .map_err(|e| EngineError::new(ErrorCode::STOR0001, e.to_string()))
}
