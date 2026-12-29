//! [`BufferManager`]: caches pages of a [`StorageBackend`] in a reserved
//! memory region, evicts with the clock algorithm and writes dirty pages
//! back only after their log records are durable.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::future::{Future, poll_fn};
use std::ops::Range;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Poll, Waker};

use urdr_io::Fs;
use urdr_storage_api::{Lsn, PAGE_SIZE, PageBuf, PageId, Result, StorageBackend, StorageError};
use urdr_wal::Wal;

use crate::vm::Region;

// Page states, in the top byte of a page's state word. The low 55 bits are
// the page's version, which grows every time an exclusive latch is
// released, so an optimistic reader can tell whether a page changed. The
// bit between them is the page's checked mark (`CHECKED`).
const EVICTED: u64 = 0;
const UNLOCKED: u64 = 1;
// 2..=250: shared, holding (state - 1) readers.
const MAX_SHARED: u64 = 250;
const LOADING: u64 = 252;
const LOCKED: u64 = 253;
/// Unlocked, and not used since the clock hand last passed.
const MARKED: u64 = 254;

/// Writes a [`BufferManager::flush_all`] keeps in flight at once.
pub const FLUSH_DEPTH: usize = 4;

/// Reads a [`BufferManager::prefetch`] keeps in flight at once. While
/// they are, the pool may hold this many pages over its capacity, as with
/// any loads that run at the same time.
pub const PREFETCH_DEPTH: usize = 16;

/// Offset of the page LSN in the page header.
pub(crate) const LSN_AT: usize = 16;

/// The LSN of the last logged change to a page.
pub(crate) fn page_lsn(bytes: &[u8; PAGE_SIZE]) -> Lsn {
    let mut b = [0u8; 8];
    b.copy_from_slice(&bytes[LSN_AT..LSN_AT + 8]);
    Lsn(u64::from_le_bytes(b))
}

const VERSION_BITS: u32 = 55;
const VERSION_MASK: u64 = (1 << VERSION_BITS) - 1;
const STATE_SHIFT: u32 = VERSION_BITS + 1;

/// The checked mark: the bytes of this version of the page passed the
/// check of whoever reads the page (for a B+tree page, the full node
/// check), so they need not be checked again.
///
/// The mark belongs to one version of the page's bytes. It sits in the
/// state word next to the version, so it is read with the same load and
/// set only by a compare-and-swap against the word the bytes were read
/// under, or by the holder of the exclusive latch. It is cleared:
///
/// - by [`BufferManager::bytes_mut`], the only way to change a page's
///   bytes, before the caller gets them;
/// - by every new version ([`word`] builds a word without the mark): the
///   release of an exclusive latch, an eviction, a load and an allocation.
///
/// A step that only changes the state and forgets to keep the mark
/// ([`in_state`]) loses it, which costs one more check and nothing else.
const CHECKED: u64 = 1 << VERSION_BITS;

fn state_of(word: u64) -> u64 {
    word >> STATE_SHIFT
}

fn version_of(word: u64) -> u64 {
    word & VERSION_MASK
}

/// A state word for `state` at `version`, without the checked mark.
fn word(state: u64, version: u64) -> u64 {
    (state << STATE_SHIFT) | (version & VERSION_MASK)
}

/// `word` moved to `state`: the same version of the same bytes, so the
/// checked mark stays as it is.
fn in_state(word: u64, state: u64) -> u64 {
    (state << STATE_SHIFT) | (word & (CHECKED | VERSION_MASK))
}

thread_local! {
    static HELD: Cell<u32> = const { Cell::new(0) };
}

/// Page latches the current thread holds. Register this with the
/// simulator's no-await check (`SimHandle::set_no_await_check`) so a task
/// that awaits while holding a latch fails the run.
pub fn held_latches() -> u32 {
    HELD.with(Cell::get)
}

fn hold(delta: i32) {
    HELD.with(|h| h.set(h.get().saturating_add_signed(delta)));
}

/// Where the buffer manager makes log records durable before it writes a
/// page back (the write-ahead rule).
pub trait LogFlush {
    /// Makes every log record up to and including `lsn` durable.
    fn flush_to(&self, lsn: Lsn) -> impl Future<Output = Result<()>>;
}

/// No log: for tests and tools that do not need crash safety.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoLog;

impl LogFlush for NoLog {
    async fn flush_to(&self, _lsn: Lsn) -> Result<()> {
        Ok(())
    }
}

impl<F: Fs> LogFlush for Rc<Wal<F>> {
    async fn flush_to(&self, lsn: Lsn) -> Result<()> {
        self.flush(Lsn(lsn.0.saturating_add(1)))
            .await
            .map_err(|e| StorageError::Io(std::io::Error::other(format!("write-ahead log: {e}"))))
    }
}

/// Buffer manager settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferConfig {
    /// Pages kept in memory at most.
    pub capacity: usize,
    /// Highest page ID + 1 the database may reach. Address space for this
    /// many pages is reserved (it costs no memory), plus 8 bytes of state
    /// per page.
    pub max_pages: u64,
}

impl Default for BufferConfig {
    fn default() -> Self {
        Self {
            capacity: 16 * 1024,
            max_pages: 1 << 20,
        }
    }
}

#[derive(Debug, Default)]
struct Inner {
    /// Resident pages, in clock order.
    resident: Vec<u64>,
    hand: usize,
    /// Pages changed since they were last written back.
    dirty: BTreeSet<u64>,
    /// Pages being written back. One write per page at a time: two writes
    /// of different versions could reach the disk in either order.
    writing: BTreeSet<u64>,
    /// Pages kept resident by [`PagePin`]s, with their pin counts.
    pins: BTreeMap<u64, u32>,
    /// Tasks waiting for a page to finish loading or being written.
    waiters: BTreeMap<u64, Vec<Waker>>,
}

/// Counts of buffer manager events.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BufferStats {
    /// Accesses that found the page in memory.
    pub hits: u64,
    /// Pages read from the backend.
    pub misses: u64,
    /// Pages evicted.
    pub evictions: u64,
    /// Dirty pages written back.
    pub writes: u64,
}

/// A page cache in the vmcache style.
///
/// Page `n` always lives in slot `n` of a reserved memory region, so a hit
/// is one load of the page's state word. When more than
/// [`capacity`](BufferConfig::capacity) pages would be resident, the clock
/// hand evicts a page that was not used since its last pass, writing it
/// back first if it is dirty, after flushing the log up to the page's LSN.
///
/// # Latches and the async rule
///
/// [`fix_shared`](Self::fix_shared) and [`fix_exclusive`](Self::fix_exclusive)
/// are async because they may read the page from disk; the guards they
/// return are plain synchronous values. A guard must never be held across an
/// `.await`. [`read`](Self::read) runs a closure on an optimistic snapshot:
/// it takes no latch and retries if the page changed.
///
/// The manager runs on one executor thread; it is neither `Send` nor `Sync`.
/// Sharing it across threads would need atomic page reads in
/// [`read`](Self::read), and comes with the per-core executor work.
pub struct BufferManager<B: StorageBackend, L: LogFlush = NoLog> {
    backend: B,
    log: L,
    region: Region,
    states: Box<[AtomicU64]>,
    capacity: usize,
    inner: RefCell<Inner>,
    stats: Cell<BufferStats>,
}

impl<B: StorageBackend, L: LogFlush> std::fmt::Debug for BufferManager<B, L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BufferManager")
            .field("capacity", &self.capacity)
            .field("max_pages", &self.region.pages())
            .field("stats", &self.stats.get())
            .finish_non_exhaustive()
    }
}

fn full_error() -> StorageError {
    StorageError::Io(std::io::Error::other(
        "buffer pool exhausted: every resident page is latched",
    ))
}

impl<B: StorageBackend, L: LogFlush> BufferManager<B, L> {
    /// A buffer manager over `backend` that flushes `log` before writing
    /// pages back.
    pub fn new(backend: B, log: L, config: BufferConfig) -> Result<Self> {
        if config.capacity < 2 {
            return Err(StorageError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "buffer capacity must be at least 2 pages",
            )));
        }
        let region = Region::reserve(config.max_pages)?;
        let states = (0..config.max_pages).map(|_| AtomicU64::new(0)).collect();
        Ok(Self {
            backend,
            log,
            region,
            states,
            capacity: config.capacity,
            inner: RefCell::new(Inner::default()),
            stats: Cell::new(BufferStats::default()),
        })
    }

    /// The backend.
    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// Event counts so far.
    pub fn stats(&self) -> BufferStats {
        self.stats.get()
    }

    /// Pages currently in memory.
    pub fn resident(&self) -> usize {
        self.inner.borrow().resident.len()
    }

    /// Pages changed since they were last written back.
    pub fn dirty_pages(&self) -> usize {
        self.inner.borrow().dirty.len()
    }

    fn bump(&self, f: impl FnOnce(&mut BufferStats)) {
        let mut s = self.stats.get();
        f(&mut s);
        self.stats.set(s);
    }

    fn state(&self, id: PageId) -> Result<&AtomicU64> {
        usize::try_from(id.0)
            .ok()
            .and_then(|i| self.states.get(i))
            .ok_or(StorageError::PageOutOfRange(id))
    }

    fn bytes(&self, id: PageId) -> &[u8; PAGE_SIZE] {
        let p = self.region.slot_ptr(id.0).cast::<[u8; PAGE_SIZE]>();
        // SAFETY: the slot lies inside the region, is page-aligned, and the
        // page is resident (committed and loaded). The manager is
        // single-threaded and no exclusive guard is live while this shared
        // reference exists: callers hold a shared latch or run inside
        // `read`, which no task can interrupt.
        unsafe { &*p }
    }

    #[allow(clippy::mut_from_ref)]
    fn bytes_mut(&self, id: PageId) -> &mut [u8; PAGE_SIZE] {
        // Whoever gets the bytes to change them may leave anything in them,
        // so the page's checked mark goes first. This function is the only
        // way to a page's bytes for changing: no change keeps the mark.
        if let Ok(state) = self.state(id) {
            state.fetch_and(!CHECKED, Ordering::AcqRel);
        }
        let p = self.region.slot_ptr(id.0).cast::<[u8; PAGE_SIZE]>();
        // SAFETY: as for `bytes`; additionally the caller holds the page's
        // exclusive latch (or the page is LOADING and owned by the loader),
        // so no other reference to this slot exists.
        unsafe { &mut *p }
    }

    /// Makes `id` resident, reading it from the backend if needed.
    async fn ensure_resident(&self, id: PageId) -> Result<()> {
        let state = self.state(id)?;
        loop {
            let w = state.load(Ordering::Acquire);
            match state_of(w) {
                EVICTED => {
                    state.store(word(LOADING, version_of(w)), Ordering::Release);
                    let result = self.load(id).await;
                    let mut inner = self.inner.borrow_mut();
                    match &result {
                        Ok(()) => {
                            state.store(word(UNLOCKED, version_of(w)), Ordering::Release);
                            inner.resident.push(id.0);
                        }
                        Err(_) => {
                            let _ = self.region.release(id.0);
                            state.store(word(EVICTED, version_of(w)), Ordering::Release);
                        }
                    }
                    drop(inner);
                    self.wake(id);
                    self.bump(|s| s.misses += 1);
                    return result;
                }
                LOADING => self.loaded(id).await?,
                _ => {
                    self.bump(|s| s.hits += 1);
                    return Ok(());
                }
            }
        }
    }

    /// Waits until no task is loading page `id`.
    async fn loaded(&self, id: PageId) -> Result<()> {
        let state = self.state(id)?;
        self.wait_while(id, || state_of(state.load(Ordering::Acquire)) == LOADING)
            .await;
        Ok(())
    }

    async fn load(&self, id: PageId) -> Result<()> {
        self.make_room().await?;
        let mut buf = PageBuf::zeroed();
        self.backend.read_page(id, &mut buf).await?;
        self.region.commit(id.0)?;
        self.bytes_mut(id).copy_from_slice(buf.as_bytes());
        Ok(())
    }

    /// Evicts pages until there is room for one more.
    async fn make_room(&self) -> Result<()> {
        let mut idle_steps = 0usize;
        loop {
            let (id, len) = {
                let mut inner = self.inner.borrow_mut();
                let len = inner.resident.len();
                if len < self.capacity {
                    return Ok(());
                }
                if inner.hand >= len {
                    inner.hand = 0;
                }
                let id = inner.resident[inner.hand];
                inner.hand += 1;
                (PageId(id), len)
            };
            idle_steps += 1;
            if idle_steps > 3 * len + 3 {
                return Err(full_error());
            }
            let state = self.state(id)?;
            let w = state.load(Ordering::Acquire);
            match state_of(w) {
                UNLOCKED => {
                    // First pass: mark it. A use before the hand returns
                    // clears the mark and saves the page.
                    state.store(in_state(w, MARKED), Ordering::Release);
                }
                MARKED if self.inner.borrow().pins.contains_key(&id.0) => {}
                MARKED => {
                    if self.inner.borrow().dirty.contains(&id.0) {
                        self.write_back(id).await?;
                        // A write-back is progress, even when another task
                        // changed the page meanwhile: the hand gives up only
                        // after sweeps that found nothing to write or evict.
                        // Counting write-backs as idle made a pool of dirty
                        // pages that other tasks kept changing fail while
                        // there was still room to make.
                        idle_steps = 0;
                        // The page may have been used or changed meanwhile;
                        // the next pass decides again.
                        continue;
                    }
                    self.evict(id, w)?;
                    idle_steps = 0;
                }
                _ => {} // Latched or loading: skip.
            }
        }
    }

    fn evict(&self, id: PageId, expected: u64) -> Result<()> {
        let state = self.state(id)?;
        if state
            .compare_exchange(
                expected,
                // A new version, so a write-back or optimistic read that
                // started before the eviction sees that the page changed.
                word(EVICTED, version_of(expected) + 1),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            return Ok(());
        }
        self.region.release(id.0)?;
        let mut inner = self.inner.borrow_mut();
        // The clock evicts the page just behind its hand: look there
        // before searching every resident page, which took a third of the
        // database thread's time while compacting a large database.
        let at_hand = inner
            .hand
            .checked_sub(1)
            .filter(|&p| inner.resident.get(p) == Some(&id.0));
        if let Some(pos) = at_hand.or_else(|| inner.resident.iter().position(|&p| p == id.0)) {
            inner.resident.swap_remove(pos);
            if inner.hand > pos {
                inner.hand -= 1;
            }
        }
        self.bump(|s| s.evictions += 1);
        Ok(())
    }

    /// Writes a dirty page back without holding a latch across the I/O: the
    /// page is copied, the log is flushed to the copy's LSN, the copy is
    /// written, and the page is marked clean only if it did not change.
    /// Waits for a write of the page already in flight, which may have
    /// copied it before its latest change. Does nothing if the page is
    /// latched.
    async fn write_back(&self, id: PageId) -> Result<()> {
        self.write_set(&[id.0]).await
    }

    /// [`write_back`](Self::write_back) for `ids`, in ascending order, with
    /// one log flush, and one write for each run of neighbours left once
    /// latched and changed pages are taken out.
    async fn write_set(&self, ids: &[u64]) -> Result<()> {
        let mut taken: Vec<(u64, &AtomicU64, u64)> = Vec::new();
        let mut result = Ok(());
        for &id in ids {
            let state = match self.state(PageId(id)) {
                Ok(s) => s,
                Err(e) => {
                    result = Err(e);
                    break;
                }
            };
            self.wait_while(PageId(id), || self.inner.borrow().writing.contains(&id))
                .await;
            let before = state.load(Ordering::Acquire);
            // A page written since the caller listed it needs no other
            // write.
            let mut inner = self.inner.borrow_mut();
            if matches!(state_of(before), UNLOCKED | MARKED | 2..=MAX_SHARED)
                && inner.dirty.contains(&id)
                && inner.writing.insert(id)
            {
                taken.push((id, state, before));
            }
        }
        if result.is_ok() {
            result = self.write_copies(taken.clone()).await;
        }
        for &(id, ..) in &taken {
            self.inner.borrow_mut().writing.remove(&id);
            self.wake(PageId(id));
        }
        result
    }

    /// Copies the `taken` pages, flushes the log to their LSNs and writes
    /// the copies of those that did not change meanwhile.
    async fn write_copies(&self, taken: Vec<(u64, &AtomicU64, u64)>) -> Result<()> {
        if taken.is_empty() {
            return Ok(());
        }
        let mut copies: Vec<PageBuf> = Vec::with_capacity(taken.len());
        let mut lsn = Lsn(0);
        let unchanged = |(_, state, before): &(u64, &AtomicU64, u64)| {
            version_of(state.load(Ordering::Acquire)) == version_of(*before)
        };
        for t in &taken {
            let mut copy = PageBuf::zeroed();
            // A page evicted or freed while `write_set` waited for another
            // page's write is no longer in memory: its slot was released,
            // and on Windows reading it is an access violation. Its version
            // changed, so it is left out below; its copy stays zeroed.
            if unchanged(t) {
                copy.as_bytes_mut().copy_from_slice(self.bytes(PageId(t.0)));
                lsn = lsn.max(copy.raw_lsn());
            }
            copies.push(copy);
        }
        self.log.flush_to(lsn).await?;
        let max = self.backend.max_pages_per_write().max(1);
        let max_runs = self.backend.max_runs_per_write().max(1);
        let mut at = 0;
        while at < taken.len() {
            // A page changed, evicted or freed since it was copied is left
            // out: the copy may belong to a page that no longer exists, and
            // the caller looks at the page again. This is checked right
            // before each write starts, so nothing frees a page between.
            let mut runs: Vec<Range<usize>> = Vec::new();
            while at < taken.len() {
                if !unchanged(&taken[at]) {
                    at += 1;
                    continue;
                }
                let full = runs.len() == max_runs;
                match runs.last_mut() {
                    Some(r)
                        if r.end == at && r.len() < max && taken[at].0 == taken[at - 1].0 + 1 =>
                    {
                        r.end += 1;
                    }
                    _ if full => break,
                    _ => runs.push(at..at + 1),
                }
                at += 1;
            }
            let mut rest = &mut copies[..];
            let mut skipped = 0;
            let mut bufs: Vec<(PageId, &mut [PageBuf])> = Vec::with_capacity(runs.len());
            for r in &runs {
                let (run, after) = rest[r.start - skipped..].split_at_mut(r.len());
                bufs.push((PageId(taken[r.start].0), run));
                rest = after;
                skipped = r.end;
            }
            self.backend.write_runs(&mut bufs).await?;
            for r in runs {
                self.bump(|s| s.writes += r.len() as u64);
                for t in &taken[r] {
                    if unchanged(t) {
                        self.inner.borrow_mut().dirty.remove(&t.0);
                    }
                }
            }
        }
        Ok(())
    }

    /// Waits until `busy` returns false. Whoever ends the busy condition
    /// calls [`wake`](Self::wake) for the page.
    async fn wait_while(&self, id: PageId, busy: impl Fn() -> bool) {
        poll_fn(|cx| {
            if busy() {
                self.inner
                    .borrow_mut()
                    .waiters
                    .entry(id.0)
                    .or_default()
                    .push(cx.waker().clone());
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await;
    }

    /// Wakes the tasks waiting for page `id` to finish loading or writing.
    fn wake(&self, id: PageId) {
        let waiters = self.inner.borrow_mut().waiters.remove(&id.0);
        for waker in waiters.unwrap_or_default() {
            waker.wake();
        }
    }

    /// Clears the clock mark: the page was just used.
    fn touch(&self, state: &AtomicU64) {
        let w = state.load(Ordering::Acquire);
        if state_of(w) == MARKED {
            let _ = state.compare_exchange(
                w,
                in_state(w, UNLOCKED),
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }

    /// Runs `f` on page `id` without taking a latch. If the page changes
    /// while `f` runs, `f` runs again on the new contents, so `f` must have
    /// no side effects besides its result.
    pub async fn read<T>(&self, id: PageId, mut f: impl FnMut(&[u8; PAGE_SIZE]) -> T) -> Result<T> {
        self.read_checked(id, |bytes, _| f(bytes)).await
    }

    /// [`read`](Self::read) for a caller that checks the page's bytes
    /// before it trusts them, and wants to check each version of them only
    /// once.
    ///
    /// `f` also gets the page's *checked mark*: `true` when an earlier
    /// reader of these same bytes marked them as checked. When it is
    /// `false`, `f` checks the bytes and, if they pass, sets it to `true`;
    /// the page then keeps the mark until its bytes change (see
    /// [`PageWrite::bytes_mut`]) or it leaves memory. A page read from
    /// disk starts without it.
    ///
    /// The manager does not know what the check is. Everyone who reads or
    /// marks a page must mean the same check: for the pages of a B+tree,
    /// the full node check of `urdr-storage-page`.
    ///
    /// The mark is set only if the page did not change while `f` ran, in
    /// one step with that test, so a mark is never left on bytes other than
    /// the ones that passed.
    pub async fn read_checked<T>(
        &self,
        id: PageId,
        mut f: impl FnMut(&[u8; PAGE_SIZE], &mut bool) -> T,
    ) -> Result<T> {
        loop {
            self.ensure_resident(id).await?;
            let state = self.state(id)?;
            self.touch(state);
            let before = state.load(Ordering::Acquire);
            if !matches!(state_of(before), UNLOCKED | 2..=MAX_SHARED) {
                yield_once().await;
                continue;
            }
            let was_checked = before & CHECKED != 0;
            let mut checked = was_checked;
            let out = f(self.bytes(id), &mut checked);
            let after = state.load(Ordering::Acquire);
            if version_of(after) == version_of(before) && state_of(after) != EVICTED {
                if checked && !was_checked {
                    // Only onto the very word the bytes were read under: if
                    // anything happened to the page since, the mark is not
                    // set, and the next reader checks again.
                    let _ = state.compare_exchange(
                        before,
                        before | CHECKED,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    );
                }
                return Ok(out);
            }
        }
    }

    /// Fixes page `id` for reading.
    pub async fn fix_shared(&self, id: PageId) -> Result<PageRead<'_, B, L>> {
        loop {
            self.ensure_resident(id).await?;
            let state = self.state(id)?;
            self.touch(state);
            let w = state.load(Ordering::Acquire);
            let next = match state_of(w) {
                UNLOCKED => 2,
                s @ 2..MAX_SHARED => s + 1,
                _ => {
                    // Locked by a writer that has not finished yet, or full of
                    // readers; let other tasks run.
                    yield_once().await;
                    continue;
                }
            };
            if state
                .compare_exchange(w, in_state(w, next), Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                hold(1);
                return Ok(PageRead { bm: self, id });
            }
        }
    }

    /// Fixes page `id` for writing.
    pub async fn fix_exclusive(&self, id: PageId) -> Result<PageWrite<'_, B, L>> {
        loop {
            self.ensure_resident(id).await?;
            let state = self.state(id)?;
            self.touch(state);
            let w = state.load(Ordering::Acquire);
            if state_of(w) == UNLOCKED
                && state
                    .compare_exchange(w, in_state(w, LOCKED), Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                hold(1);
                return Ok(PageWrite { bm: self, id });
            }
            yield_once().await;
        }
    }

    /// Fixes page `id` for writing if that needs no waiting: the page is
    /// resident and nobody holds a latch on it. A task that needs several
    /// pages at once pins them first (which may wait), then fixes them all
    /// with this, so it never waits while holding a latch.
    pub fn try_fix_exclusive(&self, id: PageId) -> Option<PageWrite<'_, B, L>> {
        let state = self.state(id).ok()?;
        let w = state.load(Ordering::Acquire);
        if !matches!(state_of(w), UNLOCKED | MARKED) {
            return None;
        }
        state
            .compare_exchange(w, in_state(w, LOCKED), Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        hold(1);
        Some(PageWrite { bm: self, id })
    }

    /// Keeps page `id` in memory until the pin is dropped, reading it first
    /// if needed. A pin is not a latch: other tasks still read and change
    /// the page, and it may be held across `.await`. Only eviction skips a
    /// pinned page; [`free`](Self::free) still drops it.
    pub async fn pin(&self, id: PageId) -> Result<PagePin<'_, B, L>> {
        self.ensure_resident(id).await?;
        *self.inner.borrow_mut().pins.entry(id.0).or_default() += 1;
        Ok(PagePin { bm: self, id })
    }

    /// Allocates a new page in the backend and fixes it for writing. Its
    /// bytes start zeroed; the caller sets the page type and LSN.
    pub async fn allocate(&self) -> Result<PageWrite<'_, B, L>> {
        self.make_room().await?;
        let id = self.backend.allocate_page().await?;
        let state = self.state(id)?;
        // A task that followed an old pointer may be loading the page this
        // ID named before. Its load mostly fails, since the new page was
        // never written; it gets the old page when a write of that one was
        // still under way. Nobody needs the old page: it goes.
        self.loaded(id).await?;
        let mut w = state.load(Ordering::Acquire);
        if matches!(state_of(w), UNLOCKED | MARKED) {
            self.evict(id, w)?;
            w = state.load(Ordering::Acquire);
        }
        if state_of(w) != EVICTED {
            return Err(StorageError::Io(std::io::Error::other(format!(
                "backend allocated {id}, which is still cached"
            ))));
        }
        self.region.commit(id.0)?;
        self.bytes_mut(id).fill(0);
        state.store(word(LOCKED, version_of(w)), Ordering::Release);
        {
            let mut inner = self.inner.borrow_mut();
            inner.resident.push(id.0);
            inner.dirty.insert(id.0);
        }
        hold(1);
        Ok(PageWrite { bm: self, id })
    }

    /// Frees page `id`: drops it from the cache without writing it back and
    /// frees it in the backend. The page must not be latched. A load of the
    /// page by another task is waited for.
    pub async fn free(&self, id: PageId) -> Result<()> {
        let state = self.state(id)?;
        self.loaded(id).await?;
        let w = state.load(Ordering::Acquire);
        match state_of(w) {
            EVICTED => {}
            UNLOCKED | MARKED => {
                self.inner.borrow_mut().dirty.remove(&id.0);
                self.evict(id, w)?;
            }
            _ => {
                return Err(StorageError::Io(std::io::Error::other(format!(
                    "{id} is latched and cannot be freed"
                ))));
            }
        }
        self.backend.free_page(id).await
    }

    /// Writes every dirty page back (after flushing the log to its LSN) and
    /// syncs the backend.
    ///
    /// Neighbouring pages are written together, as many in one write as
    /// the backend takes ([`StorageBackend::max_pages_per_write`] and
    /// [`max_runs_per_write`](StorageBackend::max_runs_per_write)), and up
    /// to [`FLUSH_DEPTH`] such writes are in flight at once:
    /// writing pages one at a time waits out the disk's latency, and the
    /// wake-up after it, for every page. Once a write fails no more are
    /// started, the ones in flight finish, and the first error is
    /// returned.
    ///
    /// Other tasks may use the pages meanwhile. A page that changes before
    /// its write starts may stay dirty.
    pub async fn flush_all(&self) -> Result<()> {
        self.flush_changed_before(Lsn(0)).await
    }

    /// [`flush_all`](Self::flush_all) for a checkpoint that starts at
    /// `start` in the log: when it returns, every page dirty at the call is
    /// written and synced as it was then or later, or was changed since by
    /// a record at `start` or after it. Log the checkpoint record next.
    pub async fn flush_changed_before(&self, start: Lsn) -> Result<()> {
        let mut ids: Vec<u64> = self.inner.borrow().dirty.iter().copied().collect();
        loop {
            self.write_sets(self.sets_of(&ids)).await?;
            // A write leaves out a page that someone latched meanwhile, and
            // they need not have changed it.
            ids.retain(|&id| self.is_changed_before(id, start));
            if ids.is_empty() {
                break;
            }
            yield_once().await;
        }
        self.backend.sync().await
    }

    /// Whether page `id` is dirty and its last logged change is older than
    /// `start`.
    fn is_changed_before(&self, id: u64, start: Lsn) -> bool {
        if !self.inner.borrow().dirty.contains(&id) {
            return false;
        }
        let Ok(state) = self.state(PageId(id)) else {
            return false;
        };
        match state_of(state.load(Ordering::Acquire)) {
            EVICTED => false,
            // Its owner may be changing it: look again later.
            LOADING | LOCKED => start > Lsn(0),
            _ => page_lsn(self.bytes(PageId(id))) < start,
        }
    }

    /// Splits pages `ids`, in ascending order, into sets that are each
    /// written with one call to the backend.
    fn sets_of(&self, ids: &[u64]) -> Vec<Vec<u64>> {
        let max = self.backend.max_pages_per_write().max(1);
        let max_runs = self.backend.max_runs_per_write().max(1);
        let most = max.max(max_runs);
        let mut sets: Vec<Vec<u64>> = Vec::new();
        let mut runs = 0;
        let mut run = 0;
        for &id in ids {
            match sets.last_mut() {
                Some(set)
                    if set.last() == id.checked_sub(1).as_ref()
                        && run < max
                        && set.len() < most =>
                {
                    set.push(id);
                    run += 1;
                }
                Some(set) if runs < max_runs && set.len() < most => {
                    set.push(id);
                    runs += 1;
                    run = 1;
                }
                _ => {
                    sets.push(vec![id]);
                    runs = 1;
                    run = 1;
                }
            }
        }
        sets
    }

    /// Writes `sets` of pages, up to [`FLUSH_DEPTH`] at once.
    async fn write_sets(&self, sets: Vec<Vec<u64>>) -> Result<()> {
        let mut next = sets.into_iter();
        let mut in_flight: Vec<Pin<Box<dyn Future<Output = Result<()>> + '_>>> = Vec::new();
        let mut failed = None;
        poll_fn(|cx| {
            loop {
                while failed.is_none() && in_flight.len() < FLUSH_DEPTH {
                    let Some(set) = next.next() else {
                        break;
                    };
                    in_flight.push(Box::pin(async move { self.write_set(&set).await }));
                }
                if in_flight.is_empty() {
                    return Poll::Ready(());
                }
                let before = in_flight.len();
                let mut i = 0;
                while i < in_flight.len() {
                    match in_flight[i].as_mut().poll(cx) {
                        Poll::Pending => i += 1,
                        Poll::Ready(r) => {
                            // A write is never dropped half done: its page
                            // would stay marked as being written.
                            drop(in_flight.swap_remove(i));
                            if let Err(e) = r {
                                failed.get_or_insert(e);
                            }
                        }
                    }
                }
                if in_flight.len() == before {
                    return Poll::Pending;
                }
            }
        })
        .await;
        failed.map_or(Ok(()), Err)
    }
}

impl<B: StorageBackend, L: LogFlush> BufferManager<B, L> {
    /// Reads those of pages `ids` that are not resident, up to
    /// [`PREFETCH_DEPTH`] at once, so that fixing them next finds them in
    /// memory instead of waiting for one read after another. At most half
    /// the pool's capacity is read, so the pages read first are not
    /// evicted by the last. Only a hint: nothing is pinned, and a page
    /// that cannot be read (not allocated, or past the end) is skipped;
    /// fixing it later reports the error. Once a read fails no more are
    /// started, the ones in flight finish, and the first error is
    /// returned.
    pub async fn prefetch(&self, ids: &[PageId]) -> Result<()> {
        let mut wanted: Vec<PageId> = ids
            .iter()
            .copied()
            .filter(|&id| {
                self.state(id)
                    .is_ok_and(|s| state_of(s.load(Ordering::Acquire)) == EVICTED)
            })
            .collect();
        wanted.sort_unstable_by_key(|id| id.0);
        wanted.dedup();
        wanted.truncate(self.capacity / 2);
        let mut next = wanted.into_iter();
        let mut in_flight: Vec<Pin<Box<dyn Future<Output = Result<()>> + '_>>> = Vec::new();
        let mut failed = None;
        poll_fn(|cx| {
            loop {
                while failed.is_none() && in_flight.len() < PREFETCH_DEPTH {
                    let Some(id) = next.next() else {
                        break;
                    };
                    in_flight.push(Box::pin(self.ensure_resident(id)));
                }
                if in_flight.is_empty() {
                    return Poll::Ready(());
                }
                let before = in_flight.len();
                let mut i = 0;
                while i < in_flight.len() {
                    match in_flight[i].as_mut().poll(cx) {
                        Poll::Pending => i += 1,
                        Poll::Ready(r) => {
                            // A load is never dropped half done: its page
                            // would stay marked as loading.
                            drop(in_flight.swap_remove(i));
                            match r {
                                Ok(()) => {}
                                Err(e) if is_unreadable(&e) => {}
                                Err(e) => {
                                    failed.get_or_insert(e);
                                }
                            }
                        }
                    }
                }
                if in_flight.len() == before {
                    return Poll::Pending;
                }
            }
        })
        .await;
        failed.map_or(Ok(()), Err)
    }
}

/// Whether `e` says a page was never allocated or written, which a
/// prefetch of a stale page ID may meet.
fn is_unreadable(e: &StorageError) -> bool {
    matches!(
        e,
        StorageError::PageNotAllocated(_)
            | StorageError::PageNotWritten(_)
            | StorageError::PageOutOfRange(_)
    )
}

/// Lets other tasks run once.
async fn yield_once() {
    let mut yielded = false;
    poll_fn(|cx| {
        if yielded {
            Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
    .await;
}

/// Keeps a page in memory; see [`BufferManager::pin`].
pub struct PagePin<'a, B: StorageBackend, L: LogFlush> {
    bm: &'a BufferManager<B, L>,
    id: PageId,
}

impl<B: StorageBackend, L: LogFlush> std::fmt::Debug for PagePin<'_, B, L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PagePin").field("id", &self.id).finish()
    }
}

impl<B: StorageBackend, L: LogFlush> Drop for PagePin<'_, B, L> {
    fn drop(&mut self) {
        let mut inner = self.bm.inner.borrow_mut();
        if let Some(n) = inner.pins.get_mut(&self.id.0) {
            *n -= 1;
            if *n == 0 {
                inner.pins.remove(&self.id.0);
            }
        }
    }
}

/// A shared latch on a cached page. Never hold it across an `.await`.
pub struct PageRead<'a, B: StorageBackend, L: LogFlush> {
    bm: &'a BufferManager<B, L>,
    id: PageId,
}

impl<B: StorageBackend, L: LogFlush> std::fmt::Debug for PageRead<'_, B, L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageRead").field("id", &self.id).finish()
    }
}

impl<B: StorageBackend, L: LogFlush> PageRead<'_, B, L> {
    /// The page's ID.
    pub fn id(&self) -> PageId {
        self.id
    }

    /// The page's bytes.
    pub fn bytes(&self) -> &[u8; PAGE_SIZE] {
        self.bm.bytes(self.id)
    }
}

impl<B: StorageBackend, L: LogFlush> Drop for PageRead<'_, B, L> {
    fn drop(&mut self) {
        if let Ok(state) = self.bm.state(self.id) {
            let mut w = state.load(Ordering::Acquire);
            loop {
                let s = state_of(w);
                let next = if s == 2 { UNLOCKED } else { s - 1 };
                match state.compare_exchange_weak(
                    w,
                    in_state(w, next),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => break,
                    Err(now) => w = now,
                }
            }
        }
        hold(-1);
    }
}

/// An exclusive latch on a cached page. Never hold it across an `.await`.
/// Releasing it bumps the page's version, so optimistic readers retry, and
/// the new version starts without the checked mark.
pub struct PageWrite<'a, B: StorageBackend, L: LogFlush> {
    bm: &'a BufferManager<B, L>,
    id: PageId,
}

impl<B: StorageBackend, L: LogFlush> std::fmt::Debug for PageWrite<'_, B, L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageWrite").field("id", &self.id).finish()
    }
}

impl<B: StorageBackend, L: LogFlush> PageWrite<'_, B, L> {
    /// The page's ID.
    pub fn id(&self) -> PageId {
        self.id
    }

    /// The page's bytes.
    pub fn bytes(&self) -> &[u8; PAGE_SIZE] {
        self.bm.bytes(self.id)
    }

    /// The page's bytes, for changing. Marks the page dirty and clears its
    /// checked mark ([`is_checked`](Self::is_checked)). The caller
    /// logs the change first and stores the record's LSN in the page header
    /// (bytes 16..24), so the page is not written back before its log
    /// record is durable.
    pub fn bytes_mut(&mut self) -> &mut [u8; PAGE_SIZE] {
        self.bm.inner.borrow_mut().dirty.insert(self.id.0);
        self.bm.bytes_mut(self.id)
    }

    /// Sets the page LSN (the LSN of the last log record applied to it).
    /// Like every change to the page's bytes, it clears the checked mark.
    pub fn set_lsn(&mut self, lsn: Lsn) {
        self.bytes_mut()[16..24].copy_from_slice(&lsn.0.to_le_bytes());
    }

    /// Whether the page's bytes, as they are now, were marked as checked:
    /// by [`mark_checked`](Self::mark_checked) under this latch, or by a
    /// reader before it was taken ([`BufferManager::read_checked`]). Any
    /// [`bytes_mut`](Self::bytes_mut) since clears the mark, and so does
    /// releasing the latch.
    pub fn is_checked(&self) -> bool {
        self.bm
            .state(self.id)
            .is_ok_and(|s| s.load(Ordering::Acquire) & CHECKED != 0)
    }

    /// Marks the page's bytes, as they are now, as checked. Call it only
    /// after they passed the check every reader of this page means (see
    /// [`BufferManager::read_checked`]).
    pub fn mark_checked(&self) {
        if let Ok(state) = self.bm.state(self.id) {
            // The latch holder owns the word: nobody else changes it while
            // the page is locked.
            state.fetch_or(CHECKED, Ordering::AcqRel);
        }
    }
}

impl<B: StorageBackend, L: LogFlush> Drop for PageWrite<'_, B, L> {
    fn drop(&mut self) {
        if let Ok(state) = self.bm.state(self.id) {
            let w = state.load(Ordering::Acquire);
            state.store(word(UNLOCKED, version_of(w) + 1), Ordering::Release);
        }
        hold(-1);
    }
}
