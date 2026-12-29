//! A B+tree on top of the buffer manager, over the node page format of
//! `urdr_storage_page::node`.
//!
//! # Concurrency: optimistic walks that restart
//!
//! A walk from the root to a leaf takes no latches: each step reads a page
//! with [`BufferManager::read`] and checks that the page still covers the
//! key and sits at the expected level. Between two steps the walk may wait
//! for a page to be read from disk, and meanwhile another task may split or
//! free the next page. The fence-key check notices that, and the walk starts
//! again from the root.
//!
//! A change latches only the pages it changes, and only after the walk:
//! a put latches its leaf; a split pins the page, its parent and the new
//! page (which may wait), then latches them all without waiting. No latch is
//! held across an `.await`.
//!
//! # Checking pages once
//!
//! Before any code trusts a page as a node, the page passes the full node
//! check ([`NodeRef::from_bytes`]): a damaged page is an error, and a walk
//! that lands on a page that is no longer a node starts again. The check
//! reads every entry, so it runs once for each version of a page's bytes
//! and not on every access (decision `page-check-once`): the first reader
//! of a page that was just read from disk or changed checks it and sets the
//! buffer manager's checked mark ([`BufferManager::read_checked`],
//! [`PageWrite::mark_checked`]); later readers see the mark and view the
//! page as it is. Every change to the page's bytes clears the mark. All
//! page views in this module go through `Trees::node_at` and
//! `Trees::node_of`, which do exactly that; [`Trees::node_checks`] counts
//! the full checks.
//!
//! # Logging
//!
//! Every change is logged before it is made (the write-ahead rule):
//!
//! - a put or delete is a short [`RecordKind::BTREE_PUT`] or
//!   [`RecordKind::BTREE_DEL`] note;
//! - the first time a page changes after a checkpoint, a full image of the
//!   page is logged first ([`RecordKind::PAGE_IMAGE`]), so a page torn by a
//!   crash is rebuilt from its image and the notes after it;
//! - a split is one [`RecordKind::BTREE_SPLIT`] record that describes the
//!   cut and the parent's new entries and holds only the new page's bytes;
//!   recovery cuts the page again from its state before (decision 71);
//! - a root split or the removal of an empty leaf logs the next state of
//!   every page it changes in one [`RecordKind::BTREE_PAGES`] record.
//!
//! Each is one record, so recovery never sees half of a change.
//!
//! [`recover`] replays the log into the page store after a crash.
//!
//! # Deletes
//!
//! Pages are never merged. A leaf that becomes empty is unlinked and freed
//! when its left neighbour has the same parent and can take over its key
//! range; otherwise it stays, empty, until inserts reuse it.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::future::poll_fn;
use std::ops::Range;
use std::rc::Rc;
use std::task::{Poll, Waker};

use urdr_io::Fs;
use urdr_storage_api::{
    Lsn, PAGE_SIZE, PageBuf, PageId, PageType, Result, StorageBackend, StorageError,
};
use urdr_storage_page::node::{MAX_ENTRY, Node, NodeError, NodeRef};
use urdr_wal::{RecordKind, Recovered, Wal};

pub use crate::bulk::{BulkLoad, FILL_PERCENT};
use crate::manager::{BufferManager, LSN_AT, PageWrite, page_lsn};

/// Walks that restart more often than this report an error: the tree is
/// damaged, or a task changes it faster than another can read it.
const MAX_RESTARTS: u32 = 10_000;

/// Entries a scan copies out of a leaf at first; each further batch of
/// the same scan is twice as big. A leaf of small entries holds hundreds,
/// and a lookup often needs only a few of them.
pub const FIRST_BATCH: usize = 16;

/// Marks a page that was unlinked from its tree; no walk accepts it.
const DEAD_LEVEL: u8 = 0xff;

pub(crate) fn corrupt(what: impl std::fmt::Display) -> StorageError {
    StorageError::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("B+tree: {what}"),
    ))
}

pub(crate) fn node_error(e: NodeError) -> StorageError {
    match e {
        NodeError::TooLarge => StorageError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "B+tree: key and value exceed the largest entry a page holds",
        )),
        e => corrupt(format!("{e:?}")),
    }
}

fn wal_error(e: urdr_wal::WalError) -> StorageError {
    StorageError::Io(std::io::Error::other(format!("write-ahead log: {e}")))
}

/// Whether an error means the page was freed (and maybe reused) under a
/// walk, so the walk should start again.
fn is_stale(e: &StorageError) -> bool {
    matches!(
        e,
        StorageError::PageNotAllocated(_) | StorageError::PageNotWritten(_)
    )
}

/// Where to split a full leaf or inner page for an insert of `key`: near the
/// end when `key` comes after every key on the page; right where `key`
/// goes when the leaf's previous put was the key just before it (`last_put`,
/// keys arriving in order in the middle of a page, like each new document's
/// entries under every path of an index); otherwise in the middle. Keys that
/// arrive in order then leave the pages behind them nearly full instead of
/// half full.
fn split_point(node: &NodeRef<'_>, key: &[u8], last_put: Option<&[u8]>) -> usize {
    let n = node.len();
    if node.key(n - 1).as_slice() < key {
        return (n - n / 10).clamp(1, n - 1);
    }
    let i = match node.search(key) {
        Ok(i) | Err(i) => i,
    };
    if node.level() == 0 && i >= 1 && last_put.is_some_and(|h| node.key(i - 1).as_slice() == h) {
        return i.clamp(1, n - 1);
    }
    n / 2
}

/// Whether a page takes an entry of the largest size under `key`.
///
/// A put that found its page full waits before it splits it, and another
/// task may split the page, or delete from it, meanwhile. The page that
/// covers the key may then hold one entry or none. Such a page always has
/// room, so there is nothing left to split; if it has none, it is damaged.
fn has_room(node: &NodeRef<'_>, key: &[u8]) -> bool {
    let value = [0; MAX_ENTRY];
    node.fits(key, &value[key.len().min(MAX_ENTRY)..]).is_ok()
}

/// How many leaves [`Trees`] remembers the last put key of. It forgets all
/// of them when it reaches this, which only costs a few middle splits.
const LAST_PUT_PAGES: usize = 4096;

fn is_tree_page(bytes: &[u8]) -> bool {
    bytes.len() == PAGE_SIZE
        && (bytes[6] == PageType::BTreeLeaf as u8 || bytes[6] == PageType::BTreeInner as u8)
}

/// The buffer manager, the log and the checkpoint state shared by every
/// tree of a database.
pub struct Trees<B: StorageBackend, F: Fs> {
    bm: BufferManager<B, Rc<Wal<F>>>,
    wal: Rc<Wal<F>>,
    /// Pages last changed before this LSN log a full image on their next
    /// change. It moves when a checkpoint starts.
    redo_start: Cell<Lsn>,
    /// Whether changes are logged; see [`stop_logging`](Trees::stop_logging).
    logged: Cell<bool>,
    /// A checkpoint is being taken.
    checkpointing: Cell<bool>,
    /// Those who wait to take one.
    checkpoint_waiters: RefCell<Vec<Waker>>,
    restarts: Cell<u64>,
    /// Full node checks so far.
    node_checks: Cell<u64>,
    /// The key last put into each leaf, so a split can tell keys arriving
    /// in order in the middle of a page.
    last_put: RefCell<HashMap<u64, Vec<u8>>>,
}

impl<B: StorageBackend, F: Fs> std::fmt::Debug for Trees<B, F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Trees")
            .field("bm", &self.bm)
            .field("redo_start", &self.redo_start.get())
            .finish_non_exhaustive()
    }
}

impl<B: StorageBackend, F: Fs> Trees<B, F> {
    /// Trees over `bm`, logging to `wal`. `redo_start` is where recovery
    /// would start now: [`Recovered::redo_start`] after a reopen, or the
    /// log's end LSN for a new database.
    pub fn new(bm: BufferManager<B, Rc<Wal<F>>>, wal: Rc<Wal<F>>, redo_start: Lsn) -> Self {
        Self {
            bm,
            wal,
            redo_start: Cell::new(redo_start),
            logged: Cell::new(true),
            checkpointing: Cell::new(false),
            checkpoint_waiters: RefCell::default(),
            restarts: Cell::new(0),
            node_checks: Cell::new(0),
            last_put: RefCell::new(HashMap::new()),
        }
    }

    /// The buffer manager.
    pub fn buffers(&self) -> &BufferManager<B, Rc<Wal<F>>> {
        &self.bm
    }

    /// The log the trees write to. Other page kinds that share the buffer
    /// manager (the undo pages of `urdr-txn`) log their changes here too.
    pub fn wal(&self) -> &Rc<Wal<F>> {
        &self.wal
    }

    /// Pages whose LSN is below this must log a full image before their
    /// next change: it is where recovery would start. It moves when a
    /// [`checkpoint`](Self::checkpoint) starts.
    pub fn redo_start(&self) -> Lsn {
        self.redo_start.get()
    }

    /// Walks that started again because the tree changed under them.
    pub fn restarts(&self) -> u64 {
        self.restarts.get()
    }

    /// Full node checks so far: one for each version of a page's bytes that
    /// a walk, scan or change looked at, however often it looked. A page
    /// that is read from disk again or changed is a new version.
    pub fn node_checks(&self) -> u64 {
        self.node_checks.get()
    }

    /// Runs the full node check on `bytes` and counts it.
    fn check_node(&self, bytes: &[u8; PAGE_SIZE]) -> std::result::Result<(), NodeError> {
        self.node_checks.set(self.node_checks.get() + 1);
        NodeRef::from_bytes(bytes).map(|_| ())
    }

    /// Views page bytes read with [`BufferManager::read_checked`] as a
    /// node. The full check runs unless this version of the page already
    /// passed it (`checked`); when it passes now, `checked` is set, which
    /// marks the page.
    fn node_at<'a>(
        &self,
        bytes: &'a [u8; PAGE_SIZE],
        checked: &mut bool,
    ) -> std::result::Result<NodeRef<'a>, NodeError> {
        if !*checked {
            self.check_node(bytes)?;
            *checked = true;
        }
        Ok(NodeRef::from_checked_bytes(bytes))
    }

    /// Views a latched page as a node. The full check runs unless the
    /// page's bytes are marked as checked; when it passes, they are marked.
    fn node_of<'a>(
        &self,
        page: &'a PageWrite<'_, B, Rc<Wal<F>>>,
    ) -> std::result::Result<NodeRef<'a>, NodeError> {
        if !page.is_checked() {
            self.check_node(page.bytes())?;
            page.mark_checked();
        }
        Ok(NodeRef::from_checked_bytes(page.bytes()))
    }

    /// Takes a checkpoint: writes every changed page, logs the checkpoint
    /// and drops the log before it. Pages changed from here on log a full
    /// image on their first change.
    ///
    /// Other tasks may change the trees meanwhile. One that takes a
    /// checkpoint too waits until this one has ended: a checkpoint drops the
    /// log that repairs what an older one is still writing.
    pub async fn checkpoint(&self) -> Result<()> {
        let _turn = self.checkpoint_turn().await;
        let redo = self.wal.end_lsn();
        // Before the pages are written: a page changed while they are
        // written must log its image, or a crash after the checkpoint record
        // could find it torn with no image to repair it.
        self.redo_start.set(redo);
        self.bm.flush_changed_before(redo).await?;
        self.wal.checkpoint(redo).await.map_err(wal_error)?;
        self.wal.truncate_before(redo).await.map_err(wal_error)
    }

    /// Waits until no checkpoint is being taken. The next one may be taken
    /// once what this returns is dropped.
    async fn checkpoint_turn(&self) -> CheckpointTurn<'_, B, F> {
        poll_fn(|cx| {
            if self.checkpointing.replace(true) {
                self.checkpoint_waiters
                    .borrow_mut()
                    .push(cx.waker().clone());
                return Poll::Pending;
            }
            Poll::Ready(CheckpointTurn(self))
        })
        .await
    }

    /// From here on changes to trees are not logged. Only for files that
    /// are thrown away after a crash, until a last
    /// [`checkpoint`](Self::checkpoint) has written every page, like those a
    /// [`BulkLoad`](crate::bulk::BulkLoad) fills. Pages changed so have the
    /// LSN zero: once logging trees open the files, the first change to
    /// each logs its image.
    pub fn stop_logging(&self) {
        self.logged.set(false);
    }

    /// Whether `page` must log its full image before its next change.
    fn needs_image(&self, page: &[u8; PAGE_SIZE]) -> bool {
        self.logged.get() && page_lsn(page) < self.redo_start.get()
    }

    /// Makes every logged change durable.
    pub async fn flush_log(&self) -> Result<()> {
        self.wal.flush_all().await.map_err(wal_error)
    }

    fn append(&self, kind: RecordKind, body: &[u8]) -> Result<Lsn> {
        if !self.logged.get() {
            return Ok(Lsn::ZERO);
        }
        self.wal.append(kind, 0, Lsn::ZERO, body).map_err(wal_error)
    }

    /// Logs a full image of `bytes` as page `id`.
    fn log_image(&self, id: PageId, bytes: &[u8; PAGE_SIZE]) -> Result<Lsn> {
        let mut body = Vec::with_capacity(8 + PAGE_SIZE);
        body.extend_from_slice(&id.0.to_le_bytes());
        body.extend_from_slice(bytes);
        self.append(RecordKind::PAGE_IMAGE, &body)
    }

    /// Logs a note about a change to `page`, preceded by the page's image if
    /// this is its first change since the checkpoint. Sets the page LSN.
    fn log_change(
        &self,
        page: &mut PageWrite<'_, B, Rc<Wal<F>>>,
        kind: RecordKind,
        body: &[u8],
    ) -> Result<()> {
        if self.needs_image(page.bytes()) {
            self.log_image(page.id(), page.bytes())?;
        }
        let lsn = self.append(kind, body)?;
        page.set_lsn(lsn);
        Ok(())
    }

    /// Logs a note about a change to the node on `page`
    /// ([`log_change`](Self::log_change)) and opens the node to make the
    /// change. The node passes the full check first, unless the page is
    /// marked as checked, as it is when the caller looked at it under this
    /// latch.
    fn log_and_open<'p>(
        &self,
        page: &'p mut PageWrite<'_, B, Rc<Wal<F>>>,
        kind: RecordKind,
        body: &[u8],
    ) -> Result<Node<'p>> {
        // Before anything is logged, so a damaged page fails the change
        // with nothing written.
        self.node_of(page).map_err(node_error)?;
        // Storing the record's LSN in the page header clears the checked
        // mark, as every change to the page's bytes does. The LSN is not
        // part of the node (the check reads the payload only), and the
        // latch is held from the check above to the change, so the node
        // still is as it was checked.
        self.log_change(page, kind, body)?;
        Ok(Node::open_checked_bytes(page.bytes_mut()))
    }

    /// Logs a split of `p` into `p` and `n` under parent `q` as one
    /// [`RecordKind::BTREE_SPLIT`] record and installs the next states.
    /// The record describes the cut and the parent's new entries and holds
    /// only the new page's bytes: recovery recomputes the other two from
    /// their state before, which a first change after a checkpoint logs as
    /// an image, as for a put.
    fn install_split(
        &self,
        (gq, gp, gn): Three<'_, '_, B, F>,
        (left, right, parent): (&[u8; PAGE_SIZE], &[u8; PAGE_SIZE], &[u8; PAGE_SIZE]),
        note: &SplitNote<'_>,
    ) -> Result<()> {
        for g in [&*gp, &*gq] {
            if self.needs_image(g.bytes()) {
                self.log_image(g.id(), g.bytes())?;
            }
        }
        let lsn = self.append(RecordKind::BTREE_SPLIT, &note.encode(right))?;
        for (g, bytes) in [(gp, left), (gn, right), (gq, parent)] {
            g.bytes_mut().copy_from_slice(&bytes[..]);
            g.set_lsn(lsn);
        }
        Ok(())
    }

    /// Logs the next state of several pages as one record, so recovery
    /// applies all of them or none, then installs them.
    fn install(&self, pages: &mut [(&mut Latched<'_, B, F>, &[u8; PAGE_SIZE])]) -> Result<()> {
        let mut body = Vec::with_capacity(pages.len() * (8 + PAGE_SIZE));
        for (page, bytes) in pages.iter() {
            body.extend_from_slice(&page.id().0.to_le_bytes());
            body.extend_from_slice(&bytes[..]);
        }
        let lsn = self.append(RecordKind::BTREE_PAGES, &body)?;
        for (page, bytes) in pages.iter_mut() {
            page.bytes_mut().copy_from_slice(&bytes[..]);
            page.set_lsn(lsn);
        }
        Ok(())
    }

    fn restart(&self, count: &mut u32) -> Result<()> {
        self.restarts.set(self.restarts.get() + 1);
        *count += 1;
        if *count > MAX_RESTARTS {
            return Err(corrupt("too many restarts; the tree may be damaged"));
        }
        Ok(())
    }
}

/// The right to take a checkpoint.
struct CheckpointTurn<'t, B: StorageBackend, F: Fs>(&'t Trees<B, F>);

impl<B: StorageBackend, F: Fs> Drop for CheckpointTurn<'_, B, F> {
    fn drop(&mut self) {
        self.0.checkpointing.set(false);
        for w in self.0.checkpoint_waiters.take() {
            w.wake();
        }
    }
}

/// A latched page of a tree.
type Latched<'t, B, F> = PageWrite<'t, B, Rc<Wal<F>>>;

/// Three latched pages that change together.
type Three<'a, 't, B, F> = (
    &'a mut Latched<'t, B, F>,
    &'a mut Latched<'t, B, F>,
    &'a mut Latched<'t, B, F>,
);

/// What one step of a walk found.
enum Step<T> {
    Down(PageId, u8),
    Here(T),
    Restart,
}

/// Where a walk ended.
struct Found<T> {
    /// Pages from the root to the target, inclusive.
    path: Vec<PageId>,
    value: T,
}

/// A B+tree, named by its root page, which never moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BTree {
    root: PageId,
}

/// A copy of a page's bytes, for building a page's next state.
/// A split of page `p` into `p` and the new page `n`, under parent `q`:
/// `p` keeps its entries before `at`, and the parent gains `separator`
/// pointing to `p`, then `entry` pointing to `n` (or `n` as its link when
/// `entry` is `None`).
struct SplitNote<'a> {
    p: PageId,
    n: PageId,
    q: PageId,
    at: usize,
    separator: &'a [u8],
    entry: Option<&'a [u8]>,
}

impl<'a> SplitNote<'a> {
    /// The [`RecordKind::BTREE_SPLIT`] body: `q`, `p`, `n` (8 each), `at`
    /// (2), separator length (2) and bytes, a flag (1) and, when set, the
    /// entry's length (2) and bytes, then the new page's bytes.
    fn encode(&self, right: &[u8; PAGE_SIZE]) -> Vec<u8> {
        let mut b = Vec::with_capacity(32 + self.separator.len() + PAGE_SIZE);
        for id in [self.q, self.p, self.n] {
            b.extend_from_slice(&id.0.to_le_bytes());
        }
        b.extend_from_slice(&(self.at as u16).to_le_bytes());
        b.extend_from_slice(&(self.separator.len() as u16).to_le_bytes());
        b.extend_from_slice(self.separator);
        match self.entry {
            Some(k) => {
                b.push(1);
                b.extend_from_slice(&(k.len() as u16).to_le_bytes());
                b.extend_from_slice(k);
            }
            None => b.push(0),
        }
        b.extend_from_slice(right);
        b
    }

    /// Reads a body written by [`encode`](Self::encode), with the new
    /// page's bytes.
    fn decode(b: &'a [u8]) -> Result<(Self, &'a [u8])> {
        let short = || corrupt("short split record");
        let id = |at: usize| -> Result<PageId> {
            let mut a = [0u8; 8];
            a.copy_from_slice(b.get(at..at + 8).ok_or_else(short)?);
            Ok(PageId(u64::from_le_bytes(a)))
        };
        let u16_at = |at: usize| -> Result<usize> {
            let x = b.get(at..at + 2).ok_or_else(short)?;
            Ok(u16::from_le_bytes([x[0], x[1]]) as usize)
        };
        let (q, p, n) = (id(0)?, id(8)?, id(16)?);
        let at = u16_at(24)?;
        let sep_len = u16_at(26)?;
        let separator = b.get(28..28 + sep_len).ok_or_else(short)?;
        let mut o = 28 + sep_len;
        let entry = match b.get(o).ok_or_else(short)? {
            0 => {
                o += 1;
                None
            }
            1 => {
                let len = u16_at(o + 1)?;
                let k = b.get(o + 3..o + 3 + len).ok_or_else(short)?;
                o += 3 + len;
                Some(k)
            }
            _ => return Err(corrupt("bad flag in split record")),
        };
        let right = b
            .get(o..)
            .filter(|r| r.len() == PAGE_SIZE)
            .ok_or_else(short)?;
        Ok((
            Self {
                p,
                n,
                q,
                at,
                separator,
                entry,
            },
            right,
        ))
    }
}

fn copy_of(bytes: &[u8; PAGE_SIZE]) -> Box<[u8; PAGE_SIZE]> {
    Box::new(*bytes)
}

fn zero_page() -> Box<[u8; PAGE_SIZE]> {
    Box::new([0u8; PAGE_SIZE])
}

impl BTree {
    /// Creates an empty tree.
    pub async fn create<B: StorageBackend, F: Fs>(t: &Trees<B, F>) -> Result<Self> {
        let mut page = t.bm.allocate().await?;
        let mut bytes = zero_page();
        Node::init_bytes(&mut bytes, 0, &[], &[], None).map_err(node_error)?;
        let id = page.id();
        t.install(&mut [(&mut page, &*bytes)])?;
        Ok(Self { root: id })
    }

    /// The tree whose root is `root`.
    pub fn open(root: PageId) -> Self {
        Self { root }
    }

    /// The root page.
    pub fn root(&self) -> PageId {
        self.root
    }

    /// Walks to the page at `level` that covers `key` and runs `at` on it.
    async fn walk<B: StorageBackend, F: Fs, T>(
        &self,
        t: &Trees<B, F>,
        key: &[u8],
        level: u8,
        mut at: impl FnMut(&NodeRef<'_>) -> T,
    ) -> Result<Found<T>> {
        let mut restarts = 0;
        'restart: loop {
            let mut path = vec![self.root];
            let mut id = self.root;
            let mut expect: Option<u8> = None;
            loop {
                let step =
                    t.bm.read_checked(id, |b, checked| {
                        let Ok(n) = t.node_at(b, checked) else {
                            return Step::Restart;
                        };
                        if !n.covers(key)
                            || expect.is_some_and(|l| n.level() != l)
                            || n.level() == DEAD_LEVEL
                        {
                            return Step::Restart;
                        }
                        if n.level() <= level {
                            return Step::Here(at(&n));
                        }
                        match n.child_for(key) {
                            Some(c) => Step::Down(c, n.level() - 1),
                            None => Step::Restart,
                        }
                    })
                    .await;
                let step = match step {
                    Ok(s) => s,
                    Err(e) if is_stale(&e) && id != self.root => Step::Restart,
                    Err(e) => return Err(e),
                };
                match step {
                    Step::Here(value) => return Ok(Found { path, value }),
                    Step::Down(child, child_level) => {
                        expect = Some(child_level);
                        id = child;
                        path.push(id);
                    }
                    Step::Restart => {
                        t.restart(&mut restarts)?;
                        continue 'restart;
                    }
                }
            }
        }
    }

    /// The value stored under `key`.
    pub async fn get<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        key: &[u8],
    ) -> Result<Option<Vec<u8>>> {
        let found = self
            .walk(t, key, 0, |n| n.get(key).map(<[u8]>::to_vec))
            .await?;
        Ok(found.value)
    }

    /// Reads into the buffer pool the pages that `keys` (in any order)
    /// lead to, level by level from the root down to the leaves, each
    /// level's pages at once ([`BufferManager::prefetch`]), so that putting,
    /// getting or deleting the keys next does not wait for one read after
    /// another. Only a hint: nothing is latched or pinned, and a page that
    /// changes or goes meanwhile is skipped.
    ///
    /// [`BufferManager::prefetch`]: crate::BufferManager::prefetch
    pub async fn prefetch<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        keys: &[&[u8]],
    ) -> Result<()> {
        let mut keys = keys.to_vec();
        keys.sort_unstable();
        keys.dedup();
        // Pages of the current level, each with the keys under it, and
        // whether they are leaves (unknown for the root).
        let mut level: Vec<(PageId, Range<usize>)> = vec![(self.root, 0..keys.len())];
        let mut leaves = false;
        while !level.is_empty() {
            let ids: Vec<PageId> = level.iter().map(|(id, _)| *id).collect();
            t.bm.prefetch(&ids).await?;
            if leaves {
                break;
            }
            let mut below: Vec<(PageId, Range<usize>)> = Vec::new();
            for (id, under) in level {
                let children = t.bm.read_checked(id, |b, checked| {
                    let mut out: Vec<(PageId, Range<usize>)> = Vec::new();
                    let Ok(n) = t.node_at(b, checked) else {
                        return (out, false);
                    };
                    if n.level() == 0 || n.level() == DEAD_LEVEL {
                        return (out, false);
                    }
                    for i in under.clone() {
                        let key = keys[i];
                        if !n.covers(key) {
                            continue;
                        }
                        let Some(c) = n.child_for(key) else {
                            continue;
                        };
                        match out.last_mut() {
                            Some((last, r)) if *last == c => r.end = i + 1,
                            _ => out.push((c, i..i + 1)),
                        }
                    }
                    (out, n.level() == 1)
                });
                match children.await {
                    Ok((c, to_leaves)) => {
                        leaves |= to_leaves;
                        below.extend(c);
                    }
                    Err(e) if is_stale(&e) => {}
                    Err(e) => return Err(e),
                }
            }
            level = below;
        }
        Ok(())
    }

    /// Reads into the buffer pool, several at once, the leaf that covers
    /// `from` and those after it, up to `leaves` of them, for a scan that
    /// would otherwise wait for one read after another. Only the leaves
    /// under one inner page are read, so it may be fewer. Returns the last
    /// key they can hold, after which the caller reads ahead again, or
    /// `None` when they are the tree's last. Only a hint, like
    /// [`prefetch`](Self::prefetch).
    pub async fn prefetch_from<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        from: &[u8],
        leaves: usize,
    ) -> Result<Option<Vec<u8>>> {
        let found = self
            .walk(t, from, 1, |n| {
                let mut ids = Vec::new();
                if n.level() == 0 {
                    return (ids, None);
                }
                let first = match n.search(from) {
                    Ok(i) | Err(i) => i,
                };
                for i in first..n.len() {
                    if let Some((id, _)) = n.value(i).split_first_chunk() {
                        ids.push(PageId(u64::from_le_bytes(*id)));
                    }
                    if ids.len() >= leaves {
                        return (ids, Some(n.key(i)));
                    }
                }
                ids.extend(n.link());
                let upper = n.upper();
                (ids, (!upper.is_empty()).then(|| upper.to_vec()))
            })
            .await?;
        let (ids, until) = found.value;
        t.bm.prefetch(&ids).await?;
        Ok(until)
    }

    /// Fixes leaf `id` for writing if it still covers `key`.
    async fn fix_leaf<'t, B: StorageBackend, F: Fs>(
        t: &'t Trees<B, F>,
        id: PageId,
        key: &[u8],
    ) -> Result<Option<PageWrite<'t, B, Rc<Wal<F>>>>> {
        let page = match t.bm.fix_exclusive(id).await {
            Ok(p) => p,
            Err(e) if is_stale(&e) => return Ok(None),
            Err(e) => return Err(e),
        };
        let ok = t
            .node_of(&page)
            .is_ok_and(|n| n.level() == 0 && n.covers(key));
        Ok(ok.then_some(page))
    }

    /// Stores `value` under `key`, replacing any value there.
    pub async fn put<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        key: &[u8],
        value: &[u8],
    ) -> Result<()> {
        let mut restarts = 0;
        loop {
            let leaf = *self
                .walk(t, key, 0, |_| ())
                .await?
                .path
                .last()
                .unwrap_or(&self.root);
            let Some(mut page) = Self::fix_leaf(t, leaf, key).await? else {
                t.restart(&mut restarts)?;
                continue;
            };
            let fits = t.node_of(&page).map_err(node_error)?.fits(key, value);
            match fits {
                Ok(()) => {
                    let mut body = Vec::with_capacity(10 + key.len() + value.len());
                    body.extend_from_slice(&leaf.0.to_le_bytes());
                    body.extend_from_slice(&(key.len() as u16).to_le_bytes());
                    body.extend_from_slice(key);
                    body.extend_from_slice(value);
                    t.log_and_open(&mut page, RecordKind::BTREE_PUT, &body)?
                        .insert(key, value)
                        .map_err(node_error)?;
                    let mut last = t.last_put.borrow_mut();
                    if last.len() >= LAST_PUT_PAGES {
                        last.clear();
                    }
                    last.insert(leaf.0, key.to_vec());
                    return Ok(());
                }
                Err(NodeError::Full) => {
                    drop(page);
                    self.split(t, key, 0).await?;
                }
                Err(e) => return Err(node_error(e)),
            }
        }
    }

    /// The values stored under `keys`, in the same order: one walk from the
    /// root for each run of keys that fall in the same leaf, instead of one
    /// for each key as [`get`](Self::get) needs. With the keys in ascending
    /// order, that is one walk for each leaf.
    pub async fn get_sorted<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        keys: &[&[u8]],
    ) -> Result<Vec<Option<Vec<u8>>>> {
        let mut out: Vec<Option<Vec<u8>>> = Vec::with_capacity(keys.len());
        while out.len() < keys.len() {
            let from = out.len();
            let found = self
                .walk(t, keys[from], 0, |n| {
                    let mut got = Vec::new();
                    for key in &keys[from..] {
                        if !n.covers(key) {
                            break;
                        }
                        got.push(n.search(key).ok().map(|i| n.value(i).to_vec()));
                    }
                    got
                })
                .await?;
            // The leaf covers the key it was walked for, so each walk
            // answers at least one key.
            out.extend(found.value);
        }
        Ok(out)
    }

    /// Stores each value under its key, replacing any value there, like
    /// [`put`](Self::put) for each in turn (a repeated key keeps its last
    /// value). A run of keys that fall in the same leaf is stored under one
    /// latch, after one walk and one check of the page; with the keys in
    /// ascending order, each leaf is visited once. Each key still logs its
    /// own [`RecordKind::BTREE_PUT`] record, so the log and recovery are as
    /// for `put`.
    pub async fn put_sorted<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        items: &[(&[u8], &[u8])],
    ) -> Result<()> {
        let mut restarts = 0;
        let mut i = 0;
        while i < items.len() {
            let (key, value) = items[i];
            let leaf = *self
                .walk(t, key, 0, |_| ())
                .await?
                .path
                .last()
                .unwrap_or(&self.root);
            let Some(mut page) = Self::fix_leaf(t, leaf, key).await? else {
                t.restart(&mut restarts)?;
                continue;
            };
            // The full check once, under this latch; the puts below
            // change the node only through `Node`.
            let fits = t.node_of(&page).map_err(node_error)?.fits(key, value);
            match fits {
                Ok(()) => {}
                Err(NodeError::Full) => {
                    drop(page);
                    self.split(t, key, 0).await?;
                    continue;
                }
                Err(e) => return Err(node_error(e)),
            }
            if t.needs_image(page.bytes()) {
                t.log_image(page.id(), page.bytes())?;
            }
            let mut last = Lsn::ZERO;
            let mut body = Vec::new();
            let mut node = Node::open_checked_bytes(page.bytes_mut());
            let start = i;
            while i < items.len() {
                let (key, value) = items[i];
                if i > start && node.as_ref().fits(key, value).is_err() {
                    // Out of this leaf's range, or no room: the next walk
                    // finds its leaf, or splits this one.
                    break;
                }
                body.clear();
                body.extend_from_slice(&leaf.0.to_le_bytes());
                body.extend_from_slice(&(key.len() as u16).to_le_bytes());
                body.extend_from_slice(key);
                body.extend_from_slice(value);
                last = t.append(RecordKind::BTREE_PUT, &body)?;
                node.insert(key, value).map_err(node_error)?;
                i += 1;
            }
            // The page LSN is that of the last record applied: the latch
            // is held from the first record to here, so the page is not
            // written back in between.
            page.set_lsn(last);
            let mut lp = t.last_put.borrow_mut();
            if lp.len() >= LAST_PUT_PAGES {
                lp.clear();
            }
            lp.insert(leaf.0, items[i - 1].0.to_vec());
        }
        Ok(())
    }

    /// Removes `key`; returns whether it was there.
    pub async fn delete<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        key: &[u8],
    ) -> Result<bool> {
        let mut restarts = 0;
        loop {
            let leaf = *self
                .walk(t, key, 0, |_| ())
                .await?
                .path
                .last()
                .unwrap_or(&self.root);
            let Some(mut page) = Self::fix_leaf(t, leaf, key).await? else {
                t.restart(&mut restarts)?;
                continue;
            };
            let n = t.node_of(&page).map_err(node_error)?;
            if n.search(key).is_err() {
                return Ok(false);
            }
            let mut body = Vec::with_capacity(8 + key.len());
            body.extend_from_slice(&leaf.0.to_le_bytes());
            body.extend_from_slice(key);
            let mut node = t.log_and_open(&mut page, RecordKind::BTREE_DEL, &body)?;
            node.remove(key);
            let empty = node.as_ref().is_empty();
            drop(page);
            if empty && leaf != self.root {
                self.free_empty_leaf(t, key).await?;
            }
            return Ok(true);
        }
    }

    /// Calls `f` on every entry with a key at or after `from`, in key order,
    /// until it returns `false`.
    pub async fn scan<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        from: &[u8],
        f: impl FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<()> {
        self.scan_range(t, from, None, f).await
    }

    /// Calls `f` on every entry with a key at or after `from` and before
    /// `to` (to the end when `to` is `None`), in key order, until it
    /// returns `false`.
    ///
    /// Entries are copied out of a leaf before `f` sees them, since a leaf
    /// is read optimistically and may be read again. They are copied in
    /// batches that start at [`FIRST_BATCH`] entries and double, and never
    /// past `to`, so a scan that stops early copies little beyond where it
    /// stopped.
    pub async fn scan_range<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        from: &[u8],
        to: Option<&[u8]>,
        mut f: impl FnMut(&[u8], &[u8]) -> bool,
    ) -> Result<()> {
        self.scan_owned(t, from, to, |k, v| f(&k, &v)).await
    }

    /// [`scan_range`](Self::scan_range), handing `f` each key and value
    /// as its own copy, for a caller that keeps them.
    pub async fn scan_owned<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        from: &[u8],
        to: Option<&[u8]>,
        mut f: impl FnMut(Vec<u8>, Vec<u8>) -> bool,
    ) -> Result<()> {
        // Where a batch of one leaf's entries ends.
        enum End {
            /// At `to`: the scan is over.
            To,
            /// At `max` entries: the leaf has more.
            Batch,
            /// At the end of the leaf, with its upper fence and its right
            /// sibling.
            Leaf(Vec<u8>, Option<PageId>),
        }
        let collect = |n: &NodeRef<'_>, cursor: &[u8], max: usize| {
            let mut i = match n.search(cursor) {
                Ok(i) | Err(i) => i,
            };
            let mut entries: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
            loop {
                if i >= n.len() {
                    return (entries, End::Leaf(n.upper().to_vec(), n.link()));
                }
                if entries.len() >= max {
                    return (entries, End::Batch);
                }
                let key = n.key(i);
                if to.is_some_and(|to| key.as_slice() >= to) {
                    return (entries, End::To);
                }
                entries.push((key, n.value(i).to_vec()));
                i += 1;
            }
        };
        let mut cursor = from.to_vec();
        let mut next: Option<PageId> = None;
        let mut max = FIRST_BATCH;
        loop {
            // Follow the right sibling (or read the same leaf again) if it
            // still continues where the last batch ended; otherwise walk
            // down from the root.
            let mut batch = None;
            let mut leaf = None;
            if let Some(id) = next {
                let r =
                    t.bm.read_checked(id, |b, checked| {
                        t.node_at(b, checked)
                            .ok()
                            .filter(|n| n.level() == 0 && n.covers(&cursor))
                            .map(|n| collect(&n, &cursor, max))
                    })
                    .await;
                match r {
                    Ok(b) => {
                        batch = b;
                        leaf = Some(id);
                    }
                    Err(e) if is_stale(&e) => {}
                    Err(e) => return Err(e),
                }
            }
            let (entries, end) = match batch {
                Some(b) => b,
                None => {
                    let found = self
                        .walk(t, &cursor, 0, |n| collect(n, &cursor, max))
                        .await?;
                    leaf = found.path.last().copied();
                    found.value
                }
            };
            if let (End::Batch, Some((last, _))) = (&end, entries.last()) {
                // The smallest key after the last one copied, in the same
                // leaf unless it changes meanwhile.
                cursor.clone_from(last);
                cursor.push(0);
            }
            for (k, v) in entries {
                if !f(k, v) {
                    return Ok(());
                }
            }
            match end {
                End::To => return Ok(()),
                End::Batch => {
                    next = leaf;
                    max = max.saturating_mul(2);
                }
                End::Leaf(upper, link) => {
                    if upper.is_empty() {
                        return Ok(());
                    }
                    // The smallest key above the upper fence.
                    cursor = upper;
                    cursor.push(0);
                    next = link;
                }
            }
        }
    }

    /// The entry with the greatest key before `key`, if there is one.
    ///
    /// Leaves link only to the right, so this walks down from the root:
    /// to the leaf that covers `key` and, while the leaves reached hold
    /// nothing before it, to the leaf on the left of each, which is the one
    /// that covers its lower fence. A key another task puts or deletes
    /// meanwhile may or may not be seen, as in a scan.
    pub async fn before<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        key: &[u8],
    ) -> Result<Option<(Vec<u8>, Vec<u8>)>> {
        if key.is_empty() {
            return Ok(None);
        }
        // The entry looked for is before `at`, or at it once `at` is a
        // fence.
        let mut at = key.to_vec();
        let mut fence = false;
        loop {
            let found = self
                .walk(t, &at, 0, |n| {
                    let end = match n.search(&at) {
                        Ok(i) => i + usize::from(fence),
                        Err(i) => i,
                    };
                    match end.checked_sub(1) {
                        Some(i) => Ok((n.key(i), n.value(i).to_vec())),
                        None => Err(n.lower().to_vec()),
                    }
                })
                .await?;
            match found.value {
                Ok(entry) => return Ok(Some(entry)),
                Err(lower) if lower.is_empty() => return Ok(None),
                Err(lower) => {
                    at = lower;
                    fence = true;
                }
            }
        }
    }

    /// Every page of the tree, the root first. The tree must not change
    /// meanwhile.
    pub async fn pages<B: StorageBackend, F: Fs>(&self, t: &Trees<B, F>) -> Result<Vec<PageId>> {
        let mut out = Vec::new();
        let mut todo = vec![self.root];
        while let Some(id) = todo.pop() {
            out.push(id);
            let children =
                t.bm.read_checked(id, |b, checked| -> Result<Vec<PageId>> {
                    let n = t.node_at(b, checked).map_err(node_error)?;
                    if n.level() == 0 {
                        // A leaf's link is its right sibling, not a child.
                        return Ok(Vec::new());
                    }
                    let mut c = Vec::with_capacity(n.len() + 1);
                    for i in 0..n.len() {
                        let v: [u8; 8] = n
                            .value(i)
                            .try_into()
                            .map_err(|_| corrupt("inner value is not a page ID"))?;
                        c.push(PageId(u64::from_le_bytes(v)));
                    }
                    c.extend(n.link());
                    Ok(c)
                })
                .await??;
            todo.extend(children.into_iter().rev());
        }
        Ok(out)
    }

    /// Replaces everything in this tree by the contents of `built`, a tree
    /// that a [`BulkLoad`] filled. The root keeps its page ID: one
    /// [`RecordKind::BTREE_PAGES`] record makes it a copy of `built`'s
    /// root, then `built`'s root page and every other page of the old tree
    /// are freed.
    ///
    /// `built`'s pages were not logged, so a checkpoint must have written
    /// them back since the load finished: the record makes them part of the
    /// tree, and recovery replays it on top of what is on disk. Nothing may
    /// use either tree meanwhile. A crash before the record leaves this
    /// tree as it was and `built`'s pages allocated but unused; a crash
    /// after it, some of the old pages.
    pub async fn replace_with<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        built: BTree,
    ) -> Result<()> {
        if built.root == self.root {
            return Err(corrupt("a tree cannot replace itself"));
        }
        let old = self.pages(t).await?;
        let bytes = t.bm.read(built.root, copy_of).await?;
        if !is_tree_page(&bytes[..]) {
            return Err(corrupt(format!("{} is not a tree page", built.root)));
        }
        {
            let mut root = t.bm.fix_exclusive(self.root).await?;
            t.install(&mut [(&mut root, &*bytes)])?;
        }
        t.bm.free(built.root).await?;
        for id in old.into_iter().skip(1) {
            t.bm.free(id).await?;
        }
        Ok(())
    }

    /// Splits the page at `level` that covers `key`, splitting its parent
    /// first if the parent has no room for the separator.
    async fn split<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        key: &[u8],
        level: u8,
    ) -> Result<()> {
        let mut level = level;
        let mut restarts = 0;
        // Levels whose split waits for its parent's split.
        let mut pending = Vec::new();
        loop {
            let outcome = self.split_once(t, key, level).await?;
            match outcome {
                Split::Done => match pending.pop() {
                    Some(l) => level = l,
                    None => return Ok(()),
                },
                Split::ParentFull => {
                    pending.push(level);
                    level += 1;
                }
                Split::Retry => t.restart(&mut restarts)?,
            }
        }
    }

    async fn split_once<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        key: &[u8],
        level: u8,
    ) -> Result<Split> {
        let found = self.walk(t, key, level, |n| n.level()).await?;
        if found.value != level {
            // The tree is lower than `level`: nothing to split.
            return Ok(Split::Done);
        }
        let p = *found.path.last().unwrap_or(&self.root);
        if p == self.root {
            return self.split_root(t, key, level).await;
        }
        let q = found.path[found.path.len() - 2];
        let new_id = t.bm.allocate().await?.id();
        let pins = async {
            Ok::<_, StorageError>((
                t.bm.pin(new_id).await?,
                t.bm.pin(q).await?,
                t.bm.pin(p).await?,
            ))
        }
        .await;
        let _pins = match pins {
            Ok(pins) => pins,
            Err(e) if is_stale(&e) => {
                t.bm.free(new_id).await?;
                return Ok(Split::Retry);
            }
            Err(e) => return Err(e),
        };
        // From here on nothing waits until every latch is released.
        let outcome = match (
            t.bm.try_fix_exclusive(new_id),
            t.bm.try_fix_exclusive(q),
            t.bm.try_fix_exclusive(p),
        ) {
            (Some(mut gn), Some(mut gq), Some(mut gp)) => {
                Self::split_child(t, key, level, (&mut gq, &mut gp, &mut gn))?
            }
            _ => Split::Retry,
        };
        drop(_pins);
        if !matches!(outcome, Split::Done) {
            t.bm.free(new_id).await?;
        }
        Ok(outcome)
    }

    /// Splits `p` into `p` and `n` and adds the separator to parent `q`,
    /// if the three still fit together. Waits for nothing.
    fn split_child<'g, B: StorageBackend, F: Fs>(
        t: &Trees<B, F>,
        key: &[u8],
        level: u8,
        (gq, gp, gn): Three<'_, 'g, B, F>,
    ) -> Result<Split> {
        let (p, n) = (gp.id(), gn.id());
        let (Ok(qn), Ok(pn)) = (t.node_of(gq), t.node_of(gp)) else {
            return Ok(Split::Retry);
        };
        if qn.level() != level + 1 || !qn.covers(key) || qn.child_for(key) != Some(p) {
            return Ok(Split::Retry);
        }
        if pn.level() != level || !pn.covers(key) {
            return Ok(Split::Retry);
        }
        if pn.len() < 2 {
            return if has_room(&pn, key) {
                Ok(Split::Done)
            } else {
                Err(corrupt(format!("{p} is full with fewer than two entries")))
            };
        }
        // Build the next state of all three pages on copies.
        let mut left = copy_of(gp.bytes());
        let mut right = zero_page();
        let at = split_point(&pn, key, t.last_put.borrow().get(&p.0).map(Vec::as_slice));
        let separator = Node::open_bytes(&mut left)
            .and_then(|mut l| l.split_bytes(&mut right, n, at))
            .map_err(node_error)?;
        let p_value = p.0.to_le_bytes();
        if qn.fits(&separator, &p_value).is_err() {
            return Ok(Split::ParentFull);
        }
        let entry = match qn.search(key) {
            Ok(i) | Err(i) => (i < qn.len()).then(|| qn.key(i)),
        };
        let mut parent = copy_of(gq.bytes());
        {
            let mut qm = Node::open_bytes(&mut parent).map_err(node_error)?;
            qm.insert(&separator, &p_value).map_err(node_error)?;
            if let Some(k) = &entry {
                // The entry that pointed to `p` now points to the new right
                // half; the separator entry points to `p`.
                qm.insert(k, &n.0.to_le_bytes()).map_err(node_error)?;
            } else {
                qm.set_link(Some(n));
            }
        }
        let note = SplitNote {
            p,
            n,
            q: gq.id(),
            at,
            separator: &separator,
            entry: entry.as_deref(),
        };
        t.install_split((gq, gp, gn), (&left, &right, &parent), &note)?;
        Ok(Split::Done)
    }

    /// Splits the root: its entries move into two new pages and the root
    /// becomes their parent, one level higher. The root keeps its page ID.
    async fn split_root<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        key: &[u8],
        level: u8,
    ) -> Result<Split> {
        let l_id = t.bm.allocate().await?.id();
        let pin_l = t.bm.pin(l_id).await?;
        let r_id = t.bm.allocate().await?.id();
        let pins = (pin_l, t.bm.pin(r_id).await?, t.bm.pin(self.root).await?);
        // From here on nothing waits until every latch is released.
        let outcome = match (
            t.bm.try_fix_exclusive(l_id),
            t.bm.try_fix_exclusive(r_id),
            t.bm.try_fix_exclusive(self.root),
        ) {
            (Some(mut gl), Some(mut gr), Some(mut root)) => {
                Self::split_root_pages(t, key, level, (&mut gl, &mut gr, &mut root))?
            }
            _ => Split::Retry,
        };
        drop(pins);
        if !matches!(outcome, Split::Done) {
            t.bm.free(l_id).await?;
            t.bm.free(r_id).await?;
        }
        Ok(outcome)
    }

    fn split_root_pages<'g, B: StorageBackend, F: Fs>(
        t: &Trees<B, F>,
        key: &[u8],
        level: u8,
        (gl, gr, root): Three<'_, 'g, B, F>,
    ) -> Result<Split> {
        let (l_id, r_id) = (gl.id(), gr.id());
        let Ok(rn) = t.node_of(root) else {
            return Ok(Split::Retry);
        };
        if rn.level() != level || !rn.covers(key) {
            return Ok(Split::Retry);
        }
        if rn.len() < 2 {
            return if has_room(&rn, key) {
                Ok(Split::Done)
            } else {
                Err(corrupt("the root is full with fewer than two entries"))
            };
        }
        let at = split_point(&rn, key, None);
        let mut left = copy_of(root.bytes());
        let mut right = zero_page();
        let separator = Node::open_bytes(&mut left)
            .and_then(|mut l| l.split_bytes(&mut right, r_id, at))
            .map_err(node_error)?;
        let mut top = zero_page();
        {
            let mut tn =
                Node::init_bytes(&mut top, level + 1, &[], &[], Some(r_id)).map_err(node_error)?;
            tn.insert(&separator, &l_id.0.to_le_bytes())
                .map_err(node_error)?;
        }
        t.install(&mut [(gl, &*left), (gr, &*right), (root, &*top)])?;
        Ok(Split::Done)
    }

    /// Unlinks the empty leaf that covers `key` and frees it, if its left
    /// neighbour has the same parent and can take over its key range.
    async fn free_empty_leaf<B: StorageBackend, F: Fs>(
        &self,
        t: &Trees<B, F>,
        key: &[u8],
    ) -> Result<()> {
        let found = self.walk(t, key, 0, |n| n.is_empty()).await?;
        if !found.value || found.path.len() < 2 {
            return Ok(());
        }
        let p = found.path[found.path.len() - 1];
        let q = found.path[found.path.len() - 2];
        // The left neighbour under the same parent, and the parent's entry
        // index for `p`.
        let pos =
            t.bm.read_checked(q, |b, checked| {
                let n = t.node_at(b, checked).ok()?;
                let i = match n.search(key) {
                    Ok(i) | Err(i) => i,
                };
                if i == 0 || n.child_for(key) != Some(p) {
                    return None;
                }
                let v = n.value(i - 1);
                Some(PageId(u64::from_le_bytes(v.try_into().ok()?)))
            })
            .await;
        let l = match pos {
            Ok(Some(l)) => l,
            Ok(None) => return Ok(()),
            Err(e) if is_stale(&e) => return Ok(()),
            Err(e) => return Err(e),
        };
        let pins = async {
            Ok::<_, StorageError>((t.bm.pin(q).await?, t.bm.pin(l).await?, t.bm.pin(p).await?))
        }
        .await;
        let _pins = match pins {
            Ok(pins) => pins,
            Err(e) if is_stale(&e) => return Ok(()),
            Err(e) => return Err(e),
        };
        let freed = {
            let (Some(mut gq), Some(mut gl), Some(mut gp)) = (
                t.bm.try_fix_exclusive(q),
                t.bm.try_fix_exclusive(l),
                t.bm.try_fix_exclusive(p),
            ) else {
                return Ok(());
            };
            Self::unlink(t, key, (&mut gq, &mut gl, &mut gp))?
        };
        drop(_pins);
        if freed {
            t.bm.free(p).await?;
        }
        Ok(())
    }

    /// Moves empty leaf `p`'s key range to its left neighbour `l` and drops
    /// `p` from parent `q`. Waits for nothing. Returns whether `p` was
    /// unlinked.
    fn unlink<'g, B: StorageBackend, F: Fs>(
        t: &Trees<B, F>,
        key: &[u8],
        (gq, gl, gp): Three<'_, 'g, B, F>,
    ) -> Result<bool> {
        let (p, l) = (gp.id(), gl.id());
        let (Ok(qn), Ok(ln), Ok(pn)) = (t.node_of(gq), t.node_of(gl), t.node_of(gp)) else {
            return Ok(false);
        };
        if qn.level() != 1 || !qn.covers(key) || qn.child_for(key) != Some(p) {
            return Ok(false);
        }
        if pn.level() != 0 || !pn.is_empty() || !pn.covers(key) {
            return Ok(false);
        }
        let i = match qn.search(key) {
            Ok(i) | Err(i) => i,
        };
        if i == 0 || qn.value(i - 1) != &l.0.to_le_bytes()[..] {
            return Ok(false);
        }
        if ln.level() != 0 || ln.upper() != pn.lower() || ln.link() != Some(p) {
            return Ok(false);
        }
        // `l` takes over `p`'s range: its upper fence becomes `p`'s, and its
        // right sibling `p`'s. The shared prefix may shrink, so the entries
        // may no longer fit; then `p` stays.
        let mut left = zero_page();
        left[LSN_AT..LSN_AT + 8].copy_from_slice(&gl.bytes()[LSN_AT..LSN_AT + 8]);
        {
            let Ok(mut nl) = Node::init_bytes(&mut left, 0, ln.lower(), pn.upper(), pn.link())
            else {
                return Ok(false);
            };
            for j in 0..ln.len() {
                if nl.insert(&ln.key(j), ln.value(j)).is_err() {
                    return Ok(false);
                }
            }
        }
        let l_key = qn.key(i - 1);
        let mut parent = copy_of(gq.bytes());
        {
            let mut qm = Node::open_bytes(&mut parent).map_err(node_error)?;
            qm.remove(&l_key);
            if i < qn.len() {
                qm.insert(&qn.key(i), &l.0.to_le_bytes())
                    .map_err(node_error)?;
            } else {
                qm.set_link(Some(l));
            }
        }
        t.install(&mut [(gl, &*left), (gq, &*parent)])?;
        // Nobody may use `p` again; it is freed next and not written back.
        gp.bytes_mut()[PAGE_HEADER_LEVEL_AT] = DEAD_LEVEL;
        Ok(true)
    }
}

/// Offset of a node's level byte within the page (payload offset 8).
const PAGE_HEADER_LEVEL_AT: usize = urdr_storage_api::PAGE_HEADER_SIZE + 8;

enum Split {
    Done,
    ParentFull,
    Retry,
}

/// The page `id` as recovery has it so far: from the log, or else from
/// disk.
async fn load_for_redo<'p, B: StorageBackend>(
    backend: &B,
    pages: &'p mut BTreeMap<u64, Box<[u8; PAGE_SIZE]>>,
    id: u64,
) -> Result<&'p mut Box<[u8; PAGE_SIZE]>> {
    if let std::collections::btree_map::Entry::Vacant(slot) = pages.entry(id) {
        let mut buf = PageBuf::zeroed();
        backend
            .read_page(PageId(id), &mut buf)
            .await
            .map_err(|e| corrupt(format!("page {id} has a logged change but no image: {e}")))?;
        slot.insert(copy_of(buf.as_bytes()));
    }
    pages
        .get_mut(&id)
        .ok_or_else(|| corrupt("a page vanished during recovery"))
}

/// Replays the tree changes in `recovered` into `backend` after a crash,
/// before a buffer manager is started on it.
///
/// Each page starts from its latest full image in the log, or from its copy
/// on disk if it has none, and every note newer than the page is applied in
/// log order. A page's state is dropped where the log frees it, since the
/// page may come back as an undo or status page. Pages freed later in the
/// log are skipped.
pub async fn recover<B: StorageBackend>(backend: &B, recovered: &Recovered) -> Result<()> {
    let mut pages: BTreeMap<u64, Box<[u8; PAGE_SIZE]>> = BTreeMap::new();
    for r in &recovered.records {
        let Some(id) = r.body.get(..8).map(|b| {
            let mut a = [0u8; 8];
            a.copy_from_slice(b);
            u64::from_le_bytes(a)
        }) else {
            continue;
        };
        match r.kind {
            RecordKind::BTREE_PAGES => {
                for chunk in r.body.chunks(8 + PAGE_SIZE) {
                    let (id, bytes) = chunk
                        .split_at_checked(8)
                        .ok_or_else(|| corrupt("short pages record"))?;
                    if bytes.len() != PAGE_SIZE {
                        return Err(corrupt("short pages record"));
                    }
                    let mut a = [0u8; 8];
                    a.copy_from_slice(id);
                    let mut page = zero_page();
                    page.copy_from_slice(bytes);
                    page[LSN_AT..LSN_AT + 8].copy_from_slice(&r.lsn.0.to_le_bytes());
                    pages.insert(u64::from_le_bytes(a), page);
                }
            }
            // A freed page's changes so far are void: it may come back
            // as an undo or status page, which this replay must not
            // overwrite, or as a tree page, which a split record rebuilds.
            RecordKind::PAGE_FREE => {
                pages.remove(&id);
            }
            RecordKind::PAGE_IMAGE if is_tree_page(&r.body[8..]) => {
                let mut page = zero_page();
                page.copy_from_slice(&r.body[8..]);
                page[LSN_AT..LSN_AT + 8].copy_from_slice(&r.lsn.0.to_le_bytes());
                pages.insert(id, page);
            }
            RecordKind::BTREE_SPLIT => {
                let (note, right) = SplitNote::decode(&r.body)?;
                // The split page: cut its state before the split again.
                let page = load_for_redo(backend, &mut pages, note.p.0).await?;
                if page_lsn(page) < r.lsn {
                    let mut scratch = zero_page();
                    let sep = Node::open_bytes(page)
                        .and_then(|mut l| l.split_bytes(&mut scratch, note.n, note.at))
                        .map_err(node_error)?;
                    if sep != note.separator {
                        return Err(corrupt(format!(
                            "replaying the split of {} gives another separator",
                            note.p
                        )));
                    }
                    page[LSN_AT..LSN_AT + 8].copy_from_slice(&r.lsn.0.to_le_bytes());
                }
                // The new page, from its logged bytes.
                let mut page = zero_page();
                page.copy_from_slice(right);
                page[LSN_AT..LSN_AT + 8].copy_from_slice(&r.lsn.0.to_le_bytes());
                pages.insert(note.n.0, page);
                // The parent's new entries.
                let page = load_for_redo(backend, &mut pages, note.q.0).await?;
                if page_lsn(page) < r.lsn {
                    let mut qm = Node::open_bytes(page).map_err(node_error)?;
                    qm.insert(note.separator, &note.p.0.to_le_bytes())
                        .map_err(node_error)?;
                    match note.entry {
                        Some(k) => qm.insert(k, &note.n.0.to_le_bytes()).map_err(node_error)?,
                        None => qm.set_link(Some(note.n)),
                    }
                    page[LSN_AT..LSN_AT + 8].copy_from_slice(&r.lsn.0.to_le_bytes());
                }
            }
            RecordKind::BTREE_PUT | RecordKind::BTREE_DEL => {
                let page = load_for_redo(backend, &mut pages, id).await?;
                if page_lsn(page) >= r.lsn {
                    continue;
                }
                let mut node = Node::open_bytes(page).map_err(node_error)?;
                let body = &r.body[8..];
                if r.kind == RecordKind::BTREE_PUT {
                    let len = body
                        .get(..2)
                        .map(|b| u16::from_le_bytes([b[0], b[1]]) as usize)
                        .ok_or_else(|| corrupt("short put record"))?;
                    let (key, value) = body[2..]
                        .split_at_checked(len)
                        .ok_or_else(|| corrupt("short put record"))?;
                    node.insert(key, value).map_err(node_error)?;
                } else {
                    node.remove(body);
                }
                page[LSN_AT..LSN_AT + 8].copy_from_slice(&r.lsn.0.to_le_bytes());
            }
            _ => {}
        }
    }
    for (id, page) in pages {
        let mut buf = PageBuf::zeroed();
        buf.as_bytes_mut().copy_from_slice(&page[..]);
        match backend.write_page(PageId(id), &mut buf).await {
            Ok(()) => {}
            // Freed later in the log.
            Err(StorageError::PageNotAllocated(_)) => {}
            Err(e) => return Err(e),
        }
    }
    backend.sync().await
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use std::path::Path;

    use urdr_sim::{Sim, SimFs};
    use urdr_storage_page::PageStore;
    use urdr_wal::WalConfig;

    use super::*;
    use crate::BufferConfig;

    async fn trees(fs: &SimFs) -> Trees<PageStore<SimFs>, SimFs> {
        let id = *b"btree-unit-test!";
        let config = WalConfig {
            segment_size: 1024 * 1024,
        };
        let wal = Rc::new(
            Wal::create(fs.clone(), Path::new("/db/wal"), id, config)
                .await
                .unwrap(),
        );
        let store = PageStore::create_with_wal(fs, Path::new("/db/data"), id, Rc::clone(&wal))
            .await
            .unwrap();
        let config = BufferConfig {
            capacity: 64,
            max_pages: 1 << 16,
        };
        let bm = BufferManager::new(store, Rc::clone(&wal), config).unwrap();
        let redo = wal.end_lsn();
        Trees::new(bm, wal, redo)
    }

    /// Two tasks find the same leaf full, and the second comes to split it
    /// after the first did. Keys arriving in order cut a leaf near its end,
    /// so the half that takes the second task's key holds one entry then.
    /// (`urdr-nodestore/tests/concurrent.rs` found this with three writers.)
    #[test]
    fn a_split_after_another_tasks_split_leaves_a_page_with_room_alone() {
        let sim = Sim::new(1);
        let h = sim.handle();
        let fs = sim.fs();
        h.block_on(async move {
            let t = trees(&fs).await;
            let tree = BTree::create(&t).await.unwrap();
            let value = [7u8; 900];
            // The root itself, then a leaf below it.
            let mut n = 0u32;
            for _ in 0..2 {
                loop {
                    let key = n.to_be_bytes();
                    let leaf = tree.walk(&t, &key, 0, |_| ()).await.unwrap();
                    let page = *leaf.path.last().unwrap();
                    let full = t
                        .buffers()
                        .read(page, |b| {
                            let node = NodeRef::from_bytes(b).unwrap();
                            node.fits(&key, &value) == Err(NodeError::Full)
                        })
                        .await
                        .unwrap();
                    if full {
                        break;
                    }
                    tree.put(&t, &key, &value).await.unwrap();
                    n += 1;
                }
                // Both tasks found the leaf full, for the next two keys.
                tree.split(&t, &n.to_be_bytes(), 0).await.unwrap();
                tree.split(&t, &(n + 1).to_be_bytes(), 0).await.unwrap();
                for _ in 0..2 {
                    tree.put(&t, &n.to_be_bytes(), &value).await.unwrap();
                    n += 1;
                }
            }
            let mut found = 0u32;
            tree.scan(&t, &[], |k, v| {
                assert_eq!((k, v), (&found.to_be_bytes()[..], &value[..]));
                found += 1;
                true
            })
            .await
            .unwrap();
            assert_eq!(found, n);
        })
        .unwrap();
    }
}
