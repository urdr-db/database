//! A database directory: the page store, the log, the buffer manager, the
//! B+trees, and the transaction state over them.

use std::cell::RefCell;
use std::collections::hash_map::{Entry, RandomState};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use urdr_bufmgr::btree::{BTree, Trees};
use urdr_bufmgr::{BufferConfig, BufferManager};
use urdr_io::Fs;
use urdr_storage_api::{Features, PAGE_SIZE, PageId, PageType};
use urdr_storage_page::PageStore;
use urdr_wal::{Failure as LogFailure, Wal, WalConfig};

use crate::error::{Result, TxnError, corrupt};
use crate::pages::{
    self, PageLog, STATUS_ABORTED, STATUS_FIRST_AT, STATUS_NONE, STATUS_SLOTS, STATUS_SLOTS_AT,
    UNDO_NEXT_AT, UNDO_RECORDS_AT, UNDO_USED_AT, u16_at, u64_at,
};
use crate::undo::{UndoRecord, ptr_of, split_ptr};

/// The page store type every database uses.
pub type Store<F> = PageStore<F>;

/// Name of the data file inside a database directory.
pub const DATA_FILE: &str = "data.urdr";

/// The root page of the meta tree: the first page a fresh page store
/// hands out. [`Database::create`] checks it.
pub const META_ROOT: PageId = PageId(2);

/// How many clock values one reservation in the meta tree covers.
const CLOCK_STEP: u64 = 4096;
/// The first clock value of a new database. Values 0 and 1 are status slot
/// markers, never transaction IDs or commit timestamps.
const CLOCK_START: u64 = 16;
/// The commit timestamp of settled records: after "aborted" (1) and before
/// every snapshot (the first sees timestamp 15).
pub(crate) const SETTLED_TS: u64 = 2;

/// How many segments of log may wait in memory, not yet durable, before
/// a transaction's next write makes them durable (see
/// [`Database::bound_log`]).
pub(crate) const LOG_SEGMENTS_IN_MEMORY: u64 = 2;

const META_CLOCK: &[u8] = b"c";
const META_ROOT_PREFIX: u8 = b'r';
const META_STATUS_PREFIX: u8 = b's';
const META_UNDO_PREFIX: u8 = b'u';
/// Meta key prefix marking a named tree as versioned (a [`VTree`]), so
/// compaction knows to copy its newest versions rather than its bytes.
///
/// [`VTree`]: crate::VTree
const META_VERSIONED_PREFIX: u8 = b'v';

/// Settings for opening or creating a database.
#[derive(Debug, Clone, Copy, Default)]
pub struct DbConfig {
    /// Buffer manager size.
    pub buffer: BufferConfig,
    /// Log segment size.
    pub wal: WalConfig,
}

/// One database directory, opened. Cloning gives another handle to the
/// same database.
///
/// The database runs on one executor thread: it is neither `Send` nor
/// `Sync`, like the buffer manager below it.
pub struct Database<F: Fs + Clone> {
    pub(crate) inner: Rc<Inner<F>>,
}

impl<F: Fs + Clone> Clone for Database<F> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<F: Fs + Clone> std::fmt::Debug for Database<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Database")
            .field("dir", &self.inner.dir)
            .finish_non_exhaustive()
    }
}

pub(crate) struct Inner<F: Fs + Clone> {
    fs: F,
    dir: PathBuf,
    pub(crate) trees: Rc<Trees<Store<F>, F>>,
    pub(crate) log: PageLog<Store<F>, F>,
    pub(crate) meta: BTree,
    pub(crate) state: RefCell<State>,
    /// Snapshots in use, for garbage collection.
    pub(crate) readers: crate::txn::Readers,
    /// Secret keys for hashing records into lock IDs, drawn at random at
    /// every open (decision `hashed-write-locks`).
    pub(crate) lock_keys: RandomState,
}

impl<F: Fs + Clone> Inner<F> {
    /// The lock ID of record `key` of tree `tree`.
    pub(crate) fn lock_id(&self, tree: u64, key: &[u8]) -> u64 {
        lock_id(&self.lock_keys, tree, key)
    }
}

/// The lock ID of record `key` of tree `tree`: a keyed SipHash of both.
/// Two records with the same ID lock each other out, which costs at worst
/// a [`TxnError::WriteConflict`](crate::TxnError::WriteConflict) that was
/// not needed; one record always has the same ID, so no write slips past
/// a lock.
pub(crate) fn lock_id(keys: &RandomState, tree: u64, key: &[u8]) -> u64 {
    let mut h = keys.build_hasher();
    h.write_u64(tree);
    h.write(key);
    h.finish()
}

/// How a claim of lock `id` for transaction `owner` went.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Claim {
    /// `owner` held it already.
    Held,
    /// `owner` holds it now.
    Taken,
    /// Another transaction holds it.
    Conflict,
}

/// Claims lock `id` in `locks` for `owner`.
pub(crate) fn claim(locks: &mut HashMap<u64, u64>, id: u64, owner: u64) -> Claim {
    match locks.entry(id) {
        Entry::Occupied(e) if *e.get() == owner => Claim::Held,
        Entry::Occupied(_) => Claim::Conflict,
        Entry::Vacant(e) => {
            e.insert(owner);
            Claim::Taken
        }
    }
}

/// A transaction that was dropped without commit or abort; it is rolled
/// back at the next opportunity.
pub(crate) struct Orphan {
    pub(crate) id: u64,
    pub(crate) undo: Vec<u64>,
    pub(crate) locks: Vec<u64>,
}

#[derive(Default)]
pub(crate) struct State {
    /// The next clock value to hand out.
    clock: u64,
    /// Clock values below this are reserved in the log.
    clock_bound: u64,
    clock_extending: bool,
    /// Snapshots taken now see commits with timestamps up to this.
    pub(crate) visible: u64,
    max_done: u64,
    /// Commit timestamps whose commits are not durable yet.
    pending: BTreeSet<u64>,
    /// Transactions of this process that have not finished.
    pub(crate) active: HashSet<u64>,
    /// Records being written by an unfinished transaction: lock ID of
    /// (tree root, key) ([`lock_id`]) -> transaction.
    pub(crate) locks: HashMap<u64, u64>,
    status_pages: HashMap<u64, PageId>,
    status_creating: bool,
    pub(crate) undo_tail: Option<PageId>,
    undo_seq: u64,
    pub(crate) undo_extending: bool,
    /// Garbage collection is running.
    pub(crate) collecting: bool,
    /// Where the log ended after the last checkpoint of this process.
    checkpoint_end: u64,
    pub(crate) orphans: Vec<Orphan>,
    /// A compaction copied (or is copying) the database: it takes no new
    /// transactions until it is opened again.
    pub(crate) retired: bool,
    /// How many copies of the database are being read ([`CopyReader`]):
    /// no rebuild and no compaction starts meanwhile.
    ///
    /// [`CopyReader`]: crate::CopyReader
    pub(crate) copying: usize,
    /// While a compaction copies the database beside its transactions: the
    /// undo record of every change committed since the copy began and not
    /// yet read for it. An undo record names the record that changed.
    pub(crate) changed: Option<Vec<u64>>,
    /// A `Rebuild` is filling a tree: new transactions fail with
    /// `TxnError::Busy` until it ends.
    pub(crate) rebuilding: bool,
}

/// A future that is pending once, letting other tasks run.
struct YieldNow(bool);

impl Future for YieldNow {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            Poll::Ready(())
        } else {
            self.0 = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

/// Lets other tasks on the executor run once. Used to wait for another
/// task to finish a step without a lock that would be held across awaits.
pub fn yield_now() -> impl Future<Output = ()> {
    YieldNow(false)
}

impl<F: Fs + Clone> Database<F> {
    /// Creates a new database in `dir`, which must exist and be empty.
    pub async fn create(
        fs: &F,
        dir: &Path,
        database_id: [u8; 16],
        config: DbConfig,
    ) -> Result<Self> {
        let wal = Rc::new(Wal::create(fs.clone(), dir, database_id, config.wal).await?);
        let store = PageStore::create_with_features(
            fs,
            &dir.join(DATA_FILE),
            database_id,
            Rc::clone(&wal),
            Features {
                incompat: Features::INCOMPAT_MVCC_UNDO,
                ..Features::default()
            },
        )
        .await?;
        let bm = BufferManager::new(store, Rc::clone(&wal), config.buffer)?;
        let redo = wal.end_lsn();
        let trees = Rc::new(Trees::new(bm, wal, redo));
        let meta = BTree::create(&trees).await?;
        if meta.root() != META_ROOT {
            return Err(corrupt(format!(
                "the meta tree landed on page {}, not {}",
                meta.root().0,
                META_ROOT.0
            )));
        }
        meta.put(
            &trees,
            META_CLOCK,
            &(CLOCK_START + CLOCK_STEP).to_le_bytes(),
        )
        .await?;
        let db = Self::assemble(fs, dir, trees, meta);
        {
            let mut s = db.inner.state.borrow_mut();
            s.clock = CLOCK_START;
            s.clock_bound = CLOCK_START + CLOCK_STEP;
            s.visible = CLOCK_START - 1;
            s.max_done = CLOCK_START - 1;
        }
        db.checkpoint().await?;
        Ok(db)
    }

    /// Opens the database in `dir`, recovering from a crash if needed:
    /// replays the log, then rolls back every transaction that had not
    /// committed.
    pub async fn open(fs: &F, dir: &Path, config: DbConfig) -> Result<Self> {
        crate::compact::finish_swap(fs, dir).await?;
        let data = dir.join(DATA_FILE);
        let database_id = PageStore::open(fs, &data).await?.header().database_id;
        let (wal, recovered) = Wal::open(fs.clone(), dir, database_id).await?;
        let wal = Rc::new(wal);
        let store = PageStore::open_with_wal(fs, &data, Rc::clone(&wal), &recovered).await?;
        if store.header().features.incompat & Features::INCOMPAT_MVCC_UNDO == 0 {
            return Err(corrupt("the data file was not created by urdr-txn"));
        }
        urdr_bufmgr::btree::recover(&store, &recovered).await?;
        pages::recover(&store, &recovered).await?;
        let bm = BufferManager::new(store, Rc::clone(&wal), config.buffer)?;
        let trees = Rc::new(Trees::new(bm, wal, recovered.redo_start));
        let meta = BTree::open(META_ROOT);
        let db = Self::assemble(fs, dir, trees, meta);
        db.load_meta().await?;
        db.roll_back_unfinished().await?;
        Ok(db)
    }

    fn assemble(fs: &F, dir: &Path, trees: Rc<Trees<Store<F>, F>>, meta: BTree) -> Self {
        Self {
            inner: Rc::new(Inner {
                fs: fs.clone(),
                dir: dir.to_path_buf(),
                log: PageLog {
                    trees: Rc::clone(&trees),
                },
                trees,
                meta,
                state: RefCell::new(State::default()),
                readers: Rc::default(),
                lock_keys: RandomState::new(),
            }),
        }
    }

    /// The file system the database's files are on, for files that go
    /// with it, such as the sorted runs of an index rebuild.
    pub fn fs(&self) -> &F {
        &self.inner.fs
    }

    /// The database's directory.
    pub fn dir(&self) -> &Path {
        &self.inner.dir
    }

    /// The B+trees, buffer manager and log.
    pub fn trees(&self) -> &Trees<Store<F>, F> {
        &self.inner.trees
    }

    /// Makes the log durable once more than [`LOG_SEGMENTS_IN_MEMORY`]
    /// segments of it wait in memory (32 MiB with the default segment
    /// size). The log keeps what is not yet durable in memory, and only a
    /// commit or the cache writing back a changed page made it durable: a
    /// transaction that writes a lot, such as one building a full-text
    /// index over a large collection, kept nearly all of its log there
    /// until it committed. Writing it out early is safe: recovery rolls
    /// back the changes of a transaction that never committed, as it does
    /// when a page it changed was written back.
    pub(crate) async fn bound_log(&self) -> Result<()> {
        let trees = &self.inner.trees;
        let wal = trees.wal();
        let waiting = wal.end_lsn().0.saturating_sub(wal.durable_lsn().0);
        if waiting >= LOG_SEGMENTS_IN_MEMORY * wal.config().segment_size {
            trees.flush_log().await?;
        }
        Ok(())
    }

    /// Collects garbage (see [`collect_garbage`](Self::collect_garbage)),
    /// then writes every changed page, logs a checkpoint and drops the log
    /// before it, so the next recovery starts here.
    pub async fn checkpoint(&self) -> Result<()> {
        self.collect_garbage().await?;
        self.write_checkpoint().await
    }

    /// [`checkpoint`](Self::checkpoint) without collecting garbage, for
    /// callers that collect it in parts
    /// ([`collect_garbage_until`](Self::collect_garbage_until)).
    /// Transactions may go on meanwhile: what they log counts as logged
    /// since this checkpoint.
    pub async fn write_checkpoint(&self) -> Result<()> {
        let now = || {
            let s = self.inner.state.borrow();
            (s.clock, s.undo_seq)
        };
        let before = now();
        self.inner.trees.checkpoint().await?;
        if now() == before {
            // Only the checkpoint itself logged something.
            self.inner.state.borrow_mut().checkpoint_end = self.inner.trees.wal().end_lsn().0;
        }
        Ok(())
    }

    /// Bytes logged since the last checkpoint: how much a recovery would
    /// replay now, and roughly how much changed. Zero right after a
    /// checkpoint.
    pub fn log_since_checkpoint(&self) -> u64 {
        let end = self.inner.trees.wal().end_lsn().0;
        let since = self
            .inner
            .state
            .borrow()
            .checkpoint_end
            .max(self.inner.trees.redo_start().0);
        end.saturating_sub(since)
    }

    /// How many pages of old versions were begun since the database was
    /// created: the difference between two moments says how much there may
    /// be to collect.
    pub fn undo_pages_begun(&self) -> u64 {
        self.inner.state.borrow().undo_seq
    }

    /// Why the database takes no more writes until it is opened again: a
    /// flush of its log failed. `None` while it works.
    pub fn log_failure(&self) -> Option<LogFailure> {
        self.inner.trees.wal().failure()
    }

    /// Checkpoints if at least `log_bytes` were logged since the last
    /// checkpoint (and anything at all when `log_bytes` is 0); returns
    /// whether it did. A server calls this between requests, so old
    /// versions are collected and recovery stays short while it runs.
    pub async fn checkpoint_if_due(&self, log_bytes: u64) -> Result<bool> {
        let since = self.log_since_checkpoint();
        if since == 0 || since < log_bytes {
            return Ok(false);
        }
        self.checkpoint().await?;
        Ok(true)
    }

    async fn load_meta(&self) -> Result<()> {
        let mut entries: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        self.inner
            .meta
            .scan(&self.inner.trees, &[], |k, v| {
                entries.push((k.to_vec(), v.to_vec()));
                true
            })
            .await?;
        let mut s = self.inner.state.borrow_mut();
        for (k, v) in entries {
            let v8 = || -> Result<u64> {
                (v.len() == 8)
                    .then(|| u64_at(&v, 0))
                    .ok_or_else(|| corrupt("meta value is not 8 bytes"))
            };
            if k == META_CLOCK {
                s.clock_bound = v8()?;
            } else if k.len() == 9 && k[0] == META_STATUS_PREFIX {
                s.status_pages
                    .insert(u64::from_be_bytes(be8(&k[1..])), PageId(v8()?));
            } else if k.len() == 9 && k[0] == META_UNDO_PREFIX {
                s.undo_seq = s.undo_seq.max(u64::from_be_bytes(be8(&k[1..])) + 1);
            }
        }
        if s.clock_bound < CLOCK_START {
            return Err(corrupt("the meta tree has no clock"));
        }
        // Every value handed out before the crash is below the bound, so
        // start above it: no transaction ID is ever reused.
        s.clock = s.clock_bound;
        s.visible = s.clock_bound - 1;
        s.max_done = s.visible;
        Ok(())
    }

    /// The undo pages, oldest first.
    async fn undo_pages(&self) -> Result<Vec<PageId>> {
        Ok(self
            .undo_page_entries(usize::MAX)
            .await?
            .into_iter()
            .map(|(_, p)| p)
            .collect())
    }

    /// The undo pages with their meta tree keys, oldest first, at most
    /// `most` of them.
    pub(crate) async fn undo_page_entries(&self, most: usize) -> Result<Vec<(Vec<u8>, PageId)>> {
        let mut out = Vec::new();
        self.inner
            .meta
            .scan(&self.inner.trees, &[META_UNDO_PREFIX], |k, v| {
                if k.first() != Some(&META_UNDO_PREFIX) {
                    return false;
                }
                if v.len() == 8 {
                    out.push((k.to_vec(), PageId(u64_at(v, 0))));
                }
                out.len() < most
            })
            .await?;
        Ok(out)
    }

    /// The records of undo page `page`: (offset, record).
    pub(crate) async fn undo_records(&self, page: PageId) -> Result<Vec<(usize, UndoRecord)>> {
        let raw = self
            .inner
            .trees
            .buffers()
            .read(page, |b| {
                let used = usize::from(u16_at(b, UNDO_USED_AT)).min(PAGE_SIZE);
                let mut at = UNDO_RECORDS_AT;
                let mut found = Vec::new();
                while at + 2 <= used {
                    let len = usize::from(u16_at(b, at));
                    if len == 0 || at + 2 + len > used {
                        break;
                    }
                    found.push((at, b[at + 2..at + 2 + len].to_vec()));
                    at += 2 + len;
                }
                found
            })
            .await?;
        raw.into_iter()
            .map(|(at, body)| Ok((at, UndoRecord::decode(&body)?)))
            .collect()
    }

    /// Rolls back the changes of every transaction that has undo records
    /// but no outcome: it was running when the process stopped.
    async fn roll_back_unfinished(&self) -> Result<()> {
        let mut unfinished: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
        for page in self.undo_pages().await? {
            let records: Vec<(u64, u64)> = self
                .undo_records(page)
                .await?
                .into_iter()
                .map(|(at, r)| (r.by_txn, ptr_of(page, at)))
                .collect();
            for (txn, ptr) in records {
                if !unfinished.contains_key(&txn) && self.outcome(txn).await? != STATUS_NONE {
                    continue;
                }
                unfinished.entry(txn).or_default().push(ptr);
            }
        }
        for (txn, ptrs) in unfinished {
            self.roll_back(txn, &ptrs).await?;
        }
        Ok(())
    }

    /// Undoes the changes `undo` (in the order they were made) of `txn` and
    /// records it as aborted. Running it twice changes nothing more.
    pub(crate) async fn roll_back(&self, txn: u64, undo: &[u64]) -> Result<()> {
        let trees = &self.inner.trees;
        for &ptr in undo.iter().rev() {
            let rec = self.read_undo(ptr).await?;
            let tree = BTree::open(PageId(rec.tree));
            let Some(raw) = tree.get(trees, &rec.key).await? else {
                continue;
            };
            let current = crate::vtree::Version::decode(&raw)?;
            if current.writer != txn {
                continue;
            }
            if rec.absent() {
                tree.delete(trees, &rec.key).await?;
            } else {
                let restored = crate::vtree::Version {
                    tombstone: rec.tombstone(),
                    writer: rec.old_writer,
                    undo: rec.prev,
                    value: rec.value,
                }
                .encode();
                tree.put(trees, &rec.key, &restored).await?;
            }
            self.bound_log().await?;
        }
        self.set_outcome(txn, STATUS_ABORTED).await?;
        Ok(())
    }

    /// The B+tree stored under `name` in the meta tree, created on first
    /// use. Other layers keep their roots this way.
    pub async fn named_tree(&self, name: &str) -> Result<BTree> {
        let mut key = vec![META_ROOT_PREFIX];
        key.extend_from_slice(name.as_bytes());
        let trees = &self.inner.trees;
        if let Some(v) = self.inner.meta.get(trees, &key).await? {
            if v.len() != 8 {
                return Err(corrupt(format!("root of tree {name} is not 8 bytes")));
            }
            return Ok(BTree::open(PageId(u64_at(&v, 0))));
        }
        let tree = BTree::create(trees).await?;
        // Another task may have created it meanwhile; keep the first.
        if let Some(v) = self.inner.meta.get(trees, &key).await? {
            if v.len() == 8 {
                return Ok(BTree::open(PageId(u64_at(&v, 0))));
            }
        }
        self.inner
            .meta
            .put(trees, &key, &tree.root().0.to_le_bytes())
            .await?;
        Ok(tree)
    }

    /// Records in the meta tree that the named tree `name` is versioned.
    pub(crate) async fn mark_versioned(&self, name: &str) -> Result<()> {
        let mut key = vec![META_VERSIONED_PREFIX];
        key.extend_from_slice(name.as_bytes());
        let trees = &self.inner.trees;
        if self.inner.meta.get(trees, &key).await?.is_none() {
            self.inner.meta.put(trees, &key, &[]).await?;
        }
        Ok(())
    }

    /// Every named tree: its name, root and whether it is versioned.
    pub(crate) async fn named_trees(&self) -> Result<Vec<(String, PageId, bool)>> {
        let mut roots = Vec::new();
        let mut versioned = HashSet::new();
        self.inner
            .meta
            .scan(&self.inner.trees, &[], |k, v| {
                match k.first() {
                    Some(&META_ROOT_PREFIX) if v.len() == 8 => {
                        roots.push((k[1..].to_vec(), PageId(u64_at(v, 0))));
                    }
                    Some(&META_VERSIONED_PREFIX) => {
                        versioned.insert(k[1..].to_vec());
                    }
                    _ => {}
                }
                true
            })
            .await?;
        roots
            .into_iter()
            .map(|(name, root)| {
                let v = versioned.contains(&name);
                String::from_utf8(name)
                    .map(|n| (n, root, v))
                    .map_err(|_| corrupt("a tree name is not UTF-8"))
            })
            .collect()
    }

    /// Hands out the next clock value (a transaction ID or a commit
    /// timestamp). Values are reserved in the meta tree in steps, and a
    /// value is handed out only after its reservation is logged, so after a
    /// crash the clock restarts above every value used before.
    pub(crate) async fn tick(&self) -> Result<u64> {
        loop {
            let extend = {
                let mut s = self.inner.state.borrow_mut();
                if s.clock < s.clock_bound {
                    let v = s.clock;
                    s.clock += 1;
                    return Ok(v);
                }
                if s.clock_extending {
                    None
                } else {
                    s.clock_extending = true;
                    Some(s.clock_bound + CLOCK_STEP)
                }
            };
            match extend {
                None => yield_now().await,
                Some(bound) => {
                    let r = self
                        .inner
                        .meta
                        .put(&self.inner.trees, META_CLOCK, &bound.to_le_bytes())
                        .await;
                    let mut s = self.inner.state.borrow_mut();
                    s.clock_extending = false;
                    r?;
                    s.clock_bound = bound;
                }
            }
        }
    }

    /// The recorded outcome of `txn`: [`STATUS_NONE`], [`STATUS_ABORTED`]
    /// or its commit timestamp.
    pub(crate) async fn outcome(&self, txn: u64) -> Result<u64> {
        if txn == crate::vtree::SETTLED {
            return Ok(SETTLED_TS);
        }
        let page = self
            .inner
            .state
            .borrow()
            .status_pages
            .get(&(txn / STATUS_SLOTS))
            .copied();
        let Some(page) = page else {
            return Ok(STATUS_NONE);
        };
        let at = STATUS_SLOTS_AT + (txn % STATUS_SLOTS) as usize * 8;
        Ok(self
            .inner
            .trees
            .buffers()
            .read(page, |b| u64_at(b, at))
            .await?)
    }

    /// Records the outcome of `txn`; returns the LSN of the log record.
    pub(crate) async fn set_outcome(&self, txn: u64, value: u64) -> Result<urdr_storage_api::Lsn> {
        let index = txn / STATUS_SLOTS;
        let page = loop {
            let (page, create) = {
                let mut s = self.inner.state.borrow_mut();
                match s.status_pages.get(&index) {
                    Some(&p) => (Some(p), false),
                    None if s.status_creating => (None, false),
                    None => {
                        s.status_creating = true;
                        (None, true)
                    }
                }
            };
            if let Some(p) = page {
                break p;
            }
            if !create {
                yield_now().await;
                continue;
            }
            let made = self.create_status_page(index).await;
            let mut s = self.inner.state.borrow_mut();
            s.status_creating = false;
            let p = made?;
            s.status_pages.insert(index, p);
            break p;
        };
        let at = STATUS_SLOTS_AT + (txn % STATUS_SLOTS) as usize * 8;
        self.inner.log.write(page, at, &value.to_le_bytes()).await
    }

    async fn create_status_page(&self, index: u64) -> Result<PageId> {
        let first = index * STATUS_SLOTS;
        let page = self
            .inner
            .log
            .create(PageType::TxnStatus, |b| {
                b[STATUS_FIRST_AT..STATUS_FIRST_AT + 8].copy_from_slice(&first.to_le_bytes());
            })
            .await?;
        let mut key = vec![META_STATUS_PREFIX];
        key.extend_from_slice(&index.to_be_bytes());
        self.inner
            .meta
            .put(&self.inner.trees, &key, &page.0.to_le_bytes())
            .await?;
        Ok(page)
    }

    /// Appends an undo record; returns its pointer.
    pub(crate) async fn append_undo(&self, rec: &UndoRecord) -> Result<u64> {
        let body = rec.encode();
        let need = 2 + body.len();
        if UNDO_RECORDS_AT + need > PAGE_SIZE {
            return Err(TxnError::TooLarge {
                len: body.len(),
                max: PAGE_SIZE - UNDO_RECORDS_AT - 2,
            });
        }
        loop {
            let tail = self.inner.state.borrow().undo_tail;
            if let Some(id) = tail {
                let mut page = self.inner.trees.buffers().fix_exclusive(id).await?;
                if self.inner.state.borrow().undo_tail == Some(id) {
                    let used = usize::from(u16_at(page.bytes(), UNDO_USED_AT));
                    if used + need <= PAGE_SIZE {
                        let mut data = Vec::with_capacity(need);
                        data.extend_from_slice(&(body.len() as u16).to_le_bytes());
                        data.extend_from_slice(&body);
                        self.inner.log.write_latched(&mut page, used, &data)?;
                        self.inner.log.write_latched(
                            &mut page,
                            UNDO_USED_AT,
                            &((used + need) as u16).to_le_bytes(),
                        )?;
                        return Ok(ptr_of(id, used));
                    }
                } else {
                    continue;
                }
            }
            let start = {
                let mut s = self.inner.state.borrow_mut();
                if s.undo_extending {
                    false
                } else {
                    s.undo_extending = true;
                    true
                }
            };
            if !start {
                yield_now().await;
                continue;
            }
            let made = self.new_undo_page(tail).await;
            let mut s = self.inner.state.borrow_mut();
            s.undo_extending = false;
            s.undo_tail = Some(made?);
        }
    }

    /// Appends undo records in order, as [`append_undo`](Self::append_undo)
    /// does for each; returns their pointers. Records that fit on the tail
    /// page go there under one latch, logged as one write of the records
    /// and one of the page's used count.
    pub(crate) async fn append_undos(&self, recs: &[UndoRecord]) -> Result<Vec<u64>> {
        let mut bodies = Vec::with_capacity(recs.len());
        for rec in recs {
            let body = rec.encode();
            if UNDO_RECORDS_AT + 2 + body.len() > PAGE_SIZE {
                return Err(TxnError::TooLarge {
                    len: body.len(),
                    max: PAGE_SIZE - UNDO_RECORDS_AT - 2,
                });
            }
            bodies.push(body);
        }
        let mut out = Vec::with_capacity(recs.len());
        let mut data = Vec::new();
        while out.len() < bodies.len() {
            let tail = self.inner.state.borrow().undo_tail;
            if let Some(id) = tail {
                let mut page = self.inner.trees.buffers().fix_exclusive(id).await?;
                if self.inner.state.borrow().undo_tail != Some(id) {
                    continue;
                }
                let used = usize::from(u16_at(page.bytes(), UNDO_USED_AT));
                let mut end = used;
                data.clear();
                for body in &bodies[out.len()..] {
                    let need = 2 + body.len();
                    if end + need > PAGE_SIZE {
                        break;
                    }
                    out.push(ptr_of(id, end));
                    data.extend_from_slice(&(body.len() as u16).to_le_bytes());
                    data.extend_from_slice(body);
                    end += need;
                }
                if end > used {
                    self.inner.log.write_latched(&mut page, used, &data)?;
                    self.inner.log.write_latched(
                        &mut page,
                        UNDO_USED_AT,
                        &(end as u16).to_le_bytes(),
                    )?;
                    continue;
                }
            }
            let start = {
                let mut s = self.inner.state.borrow_mut();
                if s.undo_extending {
                    false
                } else {
                    s.undo_extending = true;
                    true
                }
            };
            if !start {
                yield_now().await;
                continue;
            }
            let made = self.new_undo_page(tail).await;
            let mut s = self.inner.state.borrow_mut();
            s.undo_extending = false;
            s.undo_tail = Some(made?);
        }
        Ok(out)
    }

    async fn new_undo_page(&self, prev: Option<PageId>) -> Result<PageId> {
        let page = self
            .inner
            .log
            .create(PageType::Undo, |b| {
                b[UNDO_USED_AT..UNDO_USED_AT + 2]
                    .copy_from_slice(&(UNDO_RECORDS_AT as u16).to_le_bytes());
            })
            .await?;
        let seq = {
            let mut s = self.inner.state.borrow_mut();
            let seq = s.undo_seq;
            s.undo_seq += 1;
            seq
        };
        let mut key = vec![META_UNDO_PREFIX];
        key.extend_from_slice(&seq.to_be_bytes());
        self.inner
            .meta
            .put(&self.inner.trees, &key, &page.0.to_le_bytes())
            .await?;
        if let Some(prev) = prev {
            self.inner
                .log
                .write(prev, UNDO_NEXT_AT, &page.0.to_le_bytes())
                .await?;
        }
        Ok(page)
    }

    /// Reads the undo record at `ptr`.
    pub(crate) async fn read_undo(&self, ptr: u64) -> Result<UndoRecord> {
        let (page, at) = split_ptr(ptr);
        let body = self
            .inner
            .trees
            .buffers()
            .read(page, |b| {
                if at + 2 > PAGE_SIZE || b[6] != PageType::Undo as u8 {
                    return None;
                }
                let len = usize::from(u16_at(b, at));
                b.get(at + 2..at + 2 + len).map(<[u8]>::to_vec)
            })
            .await?
            .ok_or_else(|| corrupt(format!("undo pointer {ptr:#x} points nowhere")))?;
        UndoRecord::decode(&body)
    }

    /// Notes that the commit with timestamp `cts`, which wrote the undo
    /// records `undo`, is durable and moves the visible horizon as far as
    /// every earlier commit allows.
    pub(crate) fn commit_done(&self, cts: u64, undo: &[u64]) {
        let mut s = self.inner.state.borrow_mut();
        if let Some(changed) = &mut s.changed {
            changed.extend_from_slice(undo);
        }
        s.pending.remove(&cts);
        s.max_done = s.max_done.max(cts);
        let horizon = match s.pending.first() {
            Some(&p) => p - 1,
            None => s.max_done,
        };
        s.visible = s.visible.max(horizon);
    }

    pub(crate) fn commit_pending(&self, cts: u64) {
        self.inner.state.borrow_mut().pending.insert(cts);
    }

    /// Whether no commit is on its way to the disk. A snapshot taken at
    /// this moment sees every commit that has ended, and so every change
    /// that [`State::changed`] holds.
    pub(crate) fn commits_landed(&self) -> bool {
        self.inner.state.borrow().pending.is_empty()
    }
}

fn be8(b: &[u8]) -> [u8; 8] {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[..8]);
    a
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use super::*;

    #[test]
    fn a_record_always_has_one_lock_id() {
        let keys = RandomState::new();
        assert_eq!(lock_id(&keys, 7, b"key"), lock_id(&keys, 7, b"key"));
        assert_ne!(lock_id(&keys, 7, b"key"), lock_id(&keys, 8, b"key"));
        assert_ne!(lock_id(&keys, 7, b"key"), lock_id(&keys, 7, b"kez"));
        // The tree and the key are hashed apart: moving a byte between
        // them gives another ID.
        assert_ne!(lock_id(&keys, 7, b""), lock_id(&keys, 0, &[7]));
    }

    /// Two records whose IDs collide lock each other out: the second
    /// transaction gets a conflict, never the lock, and the first keeps
    /// its own lock.
    #[test]
    fn colliding_records_conflict_and_never_share_a_lock() {
        let mut locks = HashMap::new();
        let id = 0x5eed;
        assert_eq!(claim(&mut locks, id, 16), Claim::Taken);
        assert_eq!(claim(&mut locks, id, 16), Claim::Held);
        assert_eq!(claim(&mut locks, id, 17), Claim::Conflict);
        assert_eq!(locks.get(&id), Some(&16));
        locks.remove(&id);
        assert_eq!(claim(&mut locks, id, 17), Claim::Taken);
    }
}
