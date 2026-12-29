//! P0-18 buffer manager tests.
//!
//! The simulation suite runs several tasks against one buffer manager over a
//! page store on the simulated disk, with caches from 8 pages to the whole
//! data set. Each task allocates, writes, reads and frees its own pages and
//! reads a set of shared pages; every read must return the page's latest
//! contents, and after `flush_all` the store must hold them too. The
//! simulator fails a run if a task awaits while it holds a page latch.
//! Readers also use the checked mark: a page that carries it must hold
//! bytes that someone checked and marked, never bytes written since.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use urdr_bufmgr::{BufferConfig, BufferManager, LogFlush, NoLog, held_latches};
use urdr_sim::{Runner, Sim, SimFs, SimHandle};
use urdr_storage_api::{
    Lsn, PAGE_SIZE, PageBuf, PageHeader, PageId, PageType, Result, StorageBackend, StorageError,
};
use urdr_storage_mem::MemBackend;
use urdr_storage_page::PageStore;
use urdr_wal::{RecordKind, Wal, WalConfig};

const HEADER: usize = 32;

/// Fills a page image for `(id, version)`: the page type, then a pattern.
fn fill(bytes: &mut [u8; PAGE_SIZE], id: PageId, version: u64) {
    bytes[6] = PageType::BTreeLeaf as u8;
    bytes[HEADER..HEADER + 8].copy_from_slice(&id.0.to_le_bytes());
    bytes[HEADER + 8..HEADER + 16].copy_from_slice(&version.to_le_bytes());
    for (i, b) in bytes[HEADER + 16..].iter_mut().enumerate() {
        *b = (i as u64).wrapping_mul(31) as u8 ^ version as u8 ^ id.0 as u8;
    }
}

fn holds(bytes: &[u8; PAGE_SIZE], id: PageId, version: u64) -> bool {
    let mut want = [0u8; PAGE_SIZE];
    fill(&mut want, id, version);
    bytes[HEADER..] == want[HEADER..] && bytes[6] == want[6]
}

fn block_on<T>(f: impl std::future::Future<Output = T>) -> T {
    Sim::new(1).handle().block_on(f).unwrap()
}

fn mem(capacity: usize) -> BufferManager<MemBackend> {
    BufferManager::new(
        MemBackend::new(),
        NoLog,
        BufferConfig {
            capacity,
            max_pages: 4096,
        },
    )
    .unwrap()
}

#[test]
fn pages_survive_eviction() {
    block_on(async {
        let bm = mem(4);
        let mut ids = Vec::new();
        for v in 0..20 {
            let mut p = bm.allocate().await.unwrap();
            let id = p.id();
            fill(p.bytes_mut(), id, v);
            drop(p);
            ids.push(id);
            assert!(bm.resident() <= 4);
        }
        for (v, id) in ids.iter().enumerate() {
            assert!(bm.read(*id, |b| holds(b, *id, v as u64)).await.unwrap());
            let p = bm.fix_shared(*id).await.unwrap();
            assert!(holds(p.bytes(), *id, v as u64));
        }
        let s = bm.stats();
        assert!(s.evictions >= 16, "{s:?}");
        assert!(s.writes >= 16, "{s:?}");
        assert!(s.misses >= 16, "{s:?}");
        assert!(s.hits > 0, "{s:?}");
    });
}

/// Pages freed anywhere in the clock, between evictions by the clock
/// hand, leave every other page cached or readable, and the pool full.
#[test]
fn frees_out_of_clock_order_mix_with_evictions() {
    block_on(async {
        let bm = mem(6);
        let mut live: Vec<(PageId, u64)> = Vec::new();
        for v in 0..120u64 {
            let mut p = bm.allocate().await.unwrap();
            let id = p.id();
            fill(p.bytes_mut(), id, v);
            drop(p);
            live.push((id, v));
            if v % 3 == 2 {
                // The page two before the newest: never the one behind
                // the hand.
                let (id, _) = live.remove(live.len() - 3);
                bm.free(id).await.unwrap();
            }
            assert!(bm.resident() <= 6);
        }
        // Full but for the page the last round freed.
        assert_eq!(bm.resident(), 5);
        for &(id, v) in &live {
            assert!(bm.read(id, |b| holds(b, id, v)).await.unwrap());
        }
        assert!(bm.stats().evictions >= 60, "{:?}", bm.stats());
    });
}

#[test]
fn hot_pages_stay_resident() {
    block_on(async {
        let bm = mem(8);
        let mut ids = Vec::new();
        for v in 0..40 {
            let mut p = bm.allocate().await.unwrap();
            let id = p.id();
            fill(p.bytes_mut(), id, v);
            ids.push(id);
        }
        bm.flush_all().await.unwrap();
        // Touch page 0 between every cold access: the clock keeps it.
        let hot = ids[0];
        let before = bm.stats().misses;
        bm.read(hot, |_| ()).await.unwrap();
        for id in &ids[1..] {
            bm.read(*id, |_| ()).await.unwrap();
            bm.read(hot, |_| ()).await.unwrap();
        }
        let misses = bm.stats().misses - before;
        assert!(
            misses <= ids.len() as u64,
            "hot page was evicted: {misses} misses"
        );
    });
}

#[test]
fn writes_bump_version_and_stay_dirty_until_flushed() {
    block_on(async {
        let bm = mem(4);
        let mut p = bm.allocate().await.unwrap();
        let id = p.id();
        fill(p.bytes_mut(), id, 1);
        drop(p);
        assert_eq!(bm.dirty_pages(), 1);
        bm.flush_all().await.unwrap();
        assert_eq!(bm.dirty_pages(), 0);
        let mut buf = PageBuf::zeroed();
        bm.backend().read_page(id, &mut buf).await.unwrap();
        assert!(holds(buf.as_bytes(), id, 1));
        // Fixing exclusively without changing bytes keeps the page clean.
        drop(bm.fix_exclusive(id).await.unwrap());
        assert_eq!(bm.dirty_pages(), 0);
        let mut p = bm.fix_exclusive(id).await.unwrap();
        fill(p.bytes_mut(), id, 2);
        drop(p);
        assert_eq!(bm.dirty_pages(), 1);
        assert!(bm.read(id, |b| holds(b, id, 2)).await.unwrap());
    });
}

#[test]
fn freed_page_is_dropped_without_write_back() {
    block_on(async {
        let bm = mem(4);
        let mut p = bm.allocate().await.unwrap();
        let id = p.id();
        fill(p.bytes_mut(), id, 1);
        drop(p);
        bm.free(id).await.unwrap();
        assert_eq!(bm.dirty_pages(), 0);
        assert_eq!(bm.resident(), 0);
        assert_eq!(bm.stats().writes, 0);
        assert!(matches!(
            bm.read(id, |_| ()).await,
            Err(StorageError::PageNotAllocated(_))
        ));
        // The backend reuses the ID; the new page starts zeroed.
        let p = bm.allocate().await.unwrap();
        assert_eq!(p.id(), id);
        assert!(p.bytes().iter().all(|&b| b == 0));
    });
}

#[test]
fn latched_page_cannot_be_freed() {
    block_on(async {
        let bm = mem(4);
        let p = bm.allocate().await.unwrap();
        let id = p.id();
        assert!(bm.free(id).await.is_err());
        drop(p);
        let r = bm.fix_shared(id).await.unwrap();
        assert!(bm.free(id).await.is_err());
        drop(r);
    });
}

#[test]
fn full_pool_of_latched_pages_is_an_error() {
    block_on(async {
        let bm = mem(2);
        let a = bm.allocate().await.unwrap();
        let b = bm.allocate().await.unwrap();
        assert!(matches!(bm.allocate().await, Err(StorageError::Io(_))));
        drop((a, b));
        assert!(bm.allocate().await.is_ok());
    });
}

#[test]
fn bad_config_and_out_of_range_pages_are_errors() {
    assert!(
        BufferManager::new(
            MemBackend::new(),
            NoLog,
            BufferConfig {
                capacity: 1,
                max_pages: 16
            }
        )
        .is_err()
    );
    block_on(async {
        let bm = mem(4);
        assert!(matches!(
            bm.read(PageId(1 << 40), |_| ()).await,
            Err(StorageError::PageOutOfRange(_))
        ));
    });
}

#[test]
fn shared_latches_count_and_release() {
    block_on(async {
        let bm = mem(4);
        let mut p = bm.allocate().await.unwrap();
        let id = p.id();
        fill(p.bytes_mut(), id, 1);
        assert_eq!(held_latches(), 1);
        drop(p);
        assert_eq!(held_latches(), 0);
        let a = bm.fix_shared(id).await.unwrap();
        let b = bm.fix_shared(id).await.unwrap();
        assert_eq!(held_latches(), 2);
        assert!(holds(a.bytes(), id, 1) && holds(b.bytes(), id, 1));
        drop((a, b));
        assert_eq!(held_latches(), 0);
        // With all readers gone a writer gets the page.
        drop(bm.fix_exclusive(id).await.unwrap());
    });
}

/// Reads `id` with [`BufferManager::read_checked`] and returns whether it
/// carried the checked mark. `mark` says whether the reader's check passes.
async fn was_checked(bm: &BufferManager<MemBackend>, id: PageId, mark: bool) -> bool {
    bm.read_checked(id, |_, checked| {
        let was = *checked;
        *checked |= mark;
        was
    })
    .await
    .unwrap()
}

#[test]
fn checked_mark_lasts_until_the_page_changes() {
    block_on(async {
        let bm = mem(4);
        let mut p = bm.allocate().await.unwrap();
        let id = p.id();
        fill(p.bytes_mut(), id, 1);
        assert!(!p.is_checked());
        drop(p);
        // A reader whose check fails leaves no mark; one whose check passes
        // leaves it, and later readers see it.
        assert!(!was_checked(&bm, id, false).await);
        assert!(!was_checked(&bm, id, false).await);
        assert!(!was_checked(&bm, id, true).await);
        assert!(was_checked(&bm, id, false).await);
        assert!(bm.read(id, |b| holds(b, id, 1)).await.unwrap());
        // Shared latches come and go without touching it.
        let (a, b) = (
            bm.fix_shared(id).await.unwrap(),
            bm.fix_shared(id).await.unwrap(),
        );
        drop((a, b));
        assert!(was_checked(&bm, id, false).await);
        // A writer sees it, and loses it with the first change.
        let mut p = bm.fix_exclusive(id).await.unwrap();
        assert!(p.is_checked());
        assert!(holds(p.bytes(), id, 1));
        assert!(p.is_checked());
        fill(p.bytes_mut(), id, 2);
        assert!(!p.is_checked());
        // Marked again under the latch, then changed again: gone again,
        // whether the bytes or only the page LSN changed.
        p.mark_checked();
        assert!(p.is_checked());
        p.set_lsn(Lsn(7));
        assert!(!p.is_checked());
        p.mark_checked();
        let _ = p.bytes_mut();
        assert!(!p.is_checked());
        // A mark set under the latch does not outlive it.
        p.mark_checked();
        drop(p);
        assert!(!was_checked(&bm, id, true).await);
        assert!(was_checked(&bm, id, false).await);
        // Nor does a mark outlive a latch that changed nothing.
        drop(bm.fix_exclusive(id).await.unwrap());
        assert!(!was_checked(&bm, id, true).await);
        let p = bm.try_fix_exclusive(id).unwrap();
        assert!(p.is_checked());
        drop(p);
        assert!(!was_checked(&bm, id, false).await);
    });
}

#[test]
fn checked_mark_does_not_survive_eviction_or_reuse() {
    block_on(async {
        let bm = mem(4);
        let mut ids = Vec::new();
        for v in 0..4 {
            let mut p = bm.allocate().await.unwrap();
            let id = p.id();
            fill(p.bytes_mut(), id, v);
            drop(p);
            assert!(!was_checked(&bm, id, true).await);
            ids.push(id);
        }
        // All four are in memory and marked. The clock hand passing over
        // them (to make room for a fifth page) marks them unused, which
        // leaves the checked mark of those that stay.
        let extra = bm.allocate().await.unwrap().id();
        assert!(bm.stats().evictions > 0);
        let mut kept = 0;
        for &id in &ids {
            let misses = bm.stats().misses;
            let was = was_checked(&bm, id, false).await;
            if bm.stats().misses == misses {
                // Still in memory: the same bytes, still marked.
                assert!(was, "{id} lost its mark in memory");
                kept += 1;
            } else {
                // Read from disk again: checked again.
                assert!(!was, "{id} kept its mark across a reload");
            }
        }
        assert!(kept > 0, "no page stayed in memory");
        // Push every page out, then read them back: no mark is left.
        bm.flush_all().await.unwrap();
        let mut more = vec![extra];
        for v in 10..20 {
            let mut p = bm.allocate().await.unwrap();
            let id = p.id();
            fill(p.bytes_mut(), id, v);
            more.push(id);
        }
        for (v, &id) in ids.iter().enumerate() {
            assert!(!was_checked(&bm, id, true).await, "{id} after eviction");
            assert!(bm.read(id, |b| holds(b, id, v as u64)).await.unwrap());
        }
        // A freed page's ID comes back for a new page, without the mark.
        let id = ids[0];
        was_checked(&bm, id, true).await;
        assert!(was_checked(&bm, id, false).await);
        bm.free(id).await.unwrap();
        let p = bm.allocate().await.unwrap();
        assert_eq!(p.id(), id);
        assert!(!p.is_checked());
        drop(p);
        assert!(!was_checked(&bm, id, false).await);
    });
}

/// A backend whose reads each wait a few turns, counting how many are
/// under way at once.
struct Overlapping {
    inner: MemBackend,
    reading: Cell<usize>,
    most: Cell<usize>,
}

impl StorageBackend for Overlapping {
    async fn read_page(&self, id: PageId, buf: &mut PageBuf) -> Result<PageHeader> {
        self.reading.set(self.reading.get() + 1);
        self.most.set(self.most.get().max(self.reading.get()));
        for _ in 0..3 {
            let mut yielded = false;
            std::future::poll_fn(|cx| {
                if yielded {
                    std::task::Poll::Ready(())
                } else {
                    yielded = true;
                    cx.waker().wake_by_ref();
                    std::task::Poll::Pending
                }
            })
            .await;
        }
        self.reading.set(self.reading.get() - 1);
        self.inner.read_page(id, buf).await
    }
    async fn write_page(&self, id: PageId, buf: &mut PageBuf) -> Result<()> {
        self.inner.write_page(id, buf).await
    }
    async fn allocate_page(&self) -> Result<PageId> {
        self.inner.allocate_page().await
    }
    async fn free_page(&self, id: PageId) -> Result<()> {
        self.inner.free_page(id).await
    }
    async fn sync(&self) -> Result<()> {
        self.inner.sync().await
    }
    fn page_count(&self) -> u64 {
        self.inner.page_count()
    }
}

#[test]
fn prefetch_reads_pages_at_once_and_skips_unreadable_ones() {
    block_on(async {
        // Pages on the backend that the pool has never read.
        let backend = Overlapping {
            inner: MemBackend::new(),
            reading: Cell::new(0),
            most: Cell::new(0),
        };
        let mut ids = Vec::new();
        for v in 0..80 {
            let id = backend.allocate_page().await.unwrap();
            let mut buf = PageBuf::zeroed();
            fill(buf.as_bytes_mut(), id, v);
            backend.write_page(id, &mut buf).await.unwrap();
            ids.push(id);
        }
        let bm = BufferManager::new(
            backend,
            NoLog,
            BufferConfig {
                capacity: 64,
                max_pages: 4096,
            },
        )
        .unwrap();
        // Twenty pages, given twice and out of order, with one never
        // allocated and one past the end.
        let mut asked: Vec<PageId> = ids[..20].iter().rev().copied().collect();
        asked.extend_from_slice(&ids[..5]);
        asked.push(PageId(4000));
        asked.push(PageId(1 << 40));
        bm.prefetch(&asked).await.unwrap();
        assert_eq!(bm.resident(), 20);
        assert_eq!(bm.backend().most.get(), urdr_bufmgr::PREFETCH_DEPTH);
        let misses = bm.stats().misses;
        for (v, id) in ids[..20].iter().enumerate() {
            assert!(bm.read(*id, |b| holds(b, *id, v as u64)).await.unwrap());
        }
        assert_eq!(
            bm.stats().misses,
            misses,
            "the reads found every page resident"
        );
        // At most half the pool is read ahead.
        bm.prefetch(&ids).await.unwrap();
        assert_eq!(bm.resident(), 20 + 32);
    });
}

/// A backend wrapper that checks the write-ahead rule on every write.
struct Checked {
    inner: MemBackend,
    flushed: Rc<Cell<u64>>,
}

impl StorageBackend for Checked {
    async fn read_page(&self, id: PageId, buf: &mut PageBuf) -> Result<PageHeader> {
        self.inner.read_page(id, buf).await
    }
    async fn write_page(&self, id: PageId, buf: &mut PageBuf) -> Result<()> {
        assert!(
            buf.raw_lsn().0 <= self.flushed.get(),
            "{id} written with LSN {} before the log was flushed past {}",
            buf.raw_lsn().0,
            self.flushed.get()
        );
        self.inner.write_page(id, buf).await
    }
    async fn allocate_page(&self) -> Result<PageId> {
        self.inner.allocate_page().await
    }
    async fn free_page(&self, id: PageId) -> Result<()> {
        self.inner.free_page(id).await
    }
    async fn sync(&self) -> Result<()> {
        self.inner.sync().await
    }
    fn page_count(&self) -> u64 {
        self.inner.page_count()
    }
}

/// A backend that writes runs of up to four pages, recording each write.
struct Runs {
    inner: MemBackend,
    flushed: Rc<Cell<u64>>,
    writes: RefCell<Vec<(u64, usize)>>,
}

impl Runs {
    fn check(&self, id: u64, buf: &PageBuf) {
        assert!(
            buf.raw_lsn().0 <= self.flushed.get(),
            "page {id} written with LSN {} before the log was flushed past {}",
            buf.raw_lsn().0,
            self.flushed.get()
        );
    }
}

impl StorageBackend for Runs {
    async fn read_page(&self, id: PageId, buf: &mut PageBuf) -> Result<PageHeader> {
        self.inner.read_page(id, buf).await
    }
    async fn write_page(&self, id: PageId, buf: &mut PageBuf) -> Result<()> {
        self.check(id.0, buf);
        self.writes.borrow_mut().push((id.0, 1));
        self.inner.write_page(id, buf).await
    }
    fn max_pages_per_write(&self) -> usize {
        4
    }
    async fn write_pages(&self, first: PageId, bufs: &mut [PageBuf]) -> Result<()> {
        assert!(bufs.len() <= 4, "{} pages in one write", bufs.len());
        self.writes.borrow_mut().push((first.0, bufs.len()));
        for (id, buf) in (first.0..).zip(bufs.iter_mut()) {
            self.check(id, buf);
            self.inner.write_page(PageId(id), buf).await?;
        }
        Ok(())
    }
    async fn allocate_page(&self) -> Result<PageId> {
        self.inner.allocate_page().await
    }
    async fn free_page(&self, id: PageId) -> Result<()> {
        self.inner.free_page(id).await
    }
    async fn sync(&self) -> Result<()> {
        self.inner.sync().await
    }
    fn page_count(&self) -> u64 {
        self.inner.page_count()
    }
}

/// A flush writes neighbouring dirty pages together, as many at once as
/// the backend takes, after flushing the log past them; a freed page
/// splits a run, and clean pages are not written.
#[test]
fn flush_writes_runs_of_neighbouring_pages() {
    block_on(async {
        let flushed = Rc::new(Cell::new(0));
        let bm = BufferManager::new(
            Runs {
                inner: MemBackend::new(),
                flushed: Rc::clone(&flushed),
                writes: RefCell::new(Vec::new()),
            },
            CountingLog {
                flushed: Rc::clone(&flushed),
                calls: Cell::new(0),
            },
            BufferConfig {
                capacity: 64,
                max_pages: 1024,
            },
        )
        .unwrap();
        let mut ids = Vec::new();
        for v in 0..20u64 {
            let mut p = bm.allocate().await.unwrap();
            let id = p.id();
            fill(p.bytes_mut(), id, v);
            p.set_lsn(Lsn(100 + v));
            ids.push(id);
        }
        assert!(ids.windows(2).all(|w| w[1].0 == w[0].0 + 1), "{ids:?}");
        bm.free(ids[9]).await.unwrap();
        bm.flush_all().await.unwrap();
        let writes = bm.backend().writes.borrow().clone();
        // Pages 0-8 and 10-19 in runs of at most four: three writes each.
        let mut written: Vec<u64> = writes
            .iter()
            .flat_map(|&(first, n)| first..first + n as u64)
            .collect();
        written.sort_unstable();
        let want: Vec<u64> = ids
            .iter()
            .map(|id| id.0)
            .filter(|&id| id != ids[9].0)
            .collect();
        assert_eq!(written, want);
        assert_eq!(writes.len(), 6, "{writes:?}");
        for (v, &id) in (0u64..).zip(&ids) {
            if id == ids[9] {
                continue;
            }
            let mut buf = PageBuf::zeroed();
            bm.backend().inner.read_page(id, &mut buf).await.unwrap();
            assert!(holds(buf.as_bytes(), id, v), "{id}");
        }
        // Everything is clean now: a second flush writes nothing.
        bm.flush_all().await.unwrap();
        assert_eq!(bm.backend().writes.borrow().len(), 6);
    });
}

struct CountingLog {
    flushed: Rc<Cell<u64>>,
    calls: Cell<u32>,
}

impl LogFlush for CountingLog {
    async fn flush_to(&self, lsn: Lsn) -> Result<()> {
        self.calls.set(self.calls.get() + 1);
        self.flushed.set(self.flushed.get().max(lsn.0));
        Ok(())
    }
}

#[test]
fn log_is_flushed_before_a_page_is_written_back() {
    block_on(async {
        let flushed = Rc::new(Cell::new(0));
        let bm = BufferManager::new(
            Checked {
                inner: MemBackend::new(),
                flushed: Rc::clone(&flushed),
            },
            CountingLog {
                flushed: Rc::clone(&flushed),
                calls: Cell::new(0),
            },
            BufferConfig {
                capacity: 3,
                max_pages: 1024,
            },
        )
        .unwrap();
        for v in 0..30u64 {
            let mut p = bm.allocate().await.unwrap();
            let id = p.id();
            fill(p.bytes_mut(), id, v);
            p.set_lsn(Lsn(1000 + v * 10));
        }
        bm.flush_all().await.unwrap();
        assert_eq!(flushed.get(), 1000 + 29 * 10);
        assert_eq!(bm.stats().writes, 30);
    });
}

#[test]
fn wal_is_durable_before_page_write_back() {
    let sim = Sim::new(7);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = *b"bufmgr-wal-test!";
            let wal = Rc::new(
                Wal::create(fs.clone(), Path::new("/db/wal"), db, WalConfig::default())
                    .await
                    .unwrap(),
            );
            let store = PageStore::create(&fs, Path::new("/db/data.urdr"), db)
                .await
                .unwrap();
            let bm = BufferManager::new(
                store,
                Rc::clone(&wal),
                BufferConfig {
                    capacity: 2,
                    max_pages: 1024,
                },
            )
            .unwrap();
            let mut ids = Vec::new();
            for v in 0..6u64 {
                let lsn = wal
                    .append(RecordKind::FIRST_USER, 1, Lsn(0), &v.to_le_bytes())
                    .unwrap();
                let mut p = bm.allocate().await.unwrap();
                let id = p.id();
                fill(p.bytes_mut(), id, v);
                p.set_lsn(lsn);
                drop(p);
                ids.push((id, lsn));
            }
            // Pages evicted so far were written only after their records.
            assert!(bm.stats().writes >= 4);
            for (id, lsn) in &ids[..4] {
                assert!(
                    wal.durable_lsn() > *lsn,
                    "{id} evicted before {lsn:?} was durable"
                );
            }
            bm.flush_all().await.unwrap();
            assert!(wal.durable_lsn() > ids[5].1);
            for (v, (id, _)) in ids.iter().enumerate() {
                let mut buf = PageBuf::zeroed();
                bm.backend().read_page(*id, &mut buf).await.unwrap();
                assert!(holds(buf.as_bytes(), *id, v as u64));
            }
        })
        .unwrap();
    sim.crash();
}

// ---------------------------------------------------------------------------
// Simulation suite.

const TASKS: u64 = 3;
const SHARED: u64 = 12;
const OPS: u32 = 150;

#[derive(Default)]
struct Model {
    /// Latest version of every live page.
    pages: BTreeMap<PageId, u64>,
    next_version: u64,
    /// The page versions some task checked and marked as checked.
    marked: std::collections::BTreeSet<(PageId, u64)>,
    /// Reads and latches that found a page's checked mark set.
    marks_seen: u64,
}

impl Model {
    fn bump(&mut self) -> u64 {
        self.next_version += 1;
        self.next_version
    }
}

type Bm = BufferManager<PageStore<SimFs>>;

async fn check_page(
    bm: &Bm,
    model: &RefCell<Model>,
    id: PageId,
    how: u64,
) -> std::result::Result<(), String> {
    let want = model.borrow().pages[&id];
    let ok = match how {
        0 => bm.read(id, |b| holds(b, id, want)).await,
        1 => bm.fix_shared(id).await.map(|p| holds(p.bytes(), id, want)),
        _ => {
            // The check here is "holds its latest version". A page that
            // carries the mark must hold a version somebody marked.
            let (ok, was) = bm
                .read_checked(id, |b, checked| {
                    let (ok, was) = (holds(b, id, want), *checked);
                    *checked |= ok;
                    (ok, was)
                })
                .await
                .map_err(|e| format!("{id}: {e}"))?;
            let mut m = model.borrow_mut();
            if was && !m.marked.contains(&(id, want)) {
                return Err(format!(
                    "{id} is marked as checked, but nobody checked version {want}"
                ));
            }
            m.marks_seen += u64::from(was);
            if ok {
                m.marked.insert((id, want));
            }
            Ok(ok)
        }
    }
    .map_err(|e| format!("{id}: {e}"))?;
    if ok {
        Ok(())
    } else {
        Err(format!("{id} does not hold version {want}"))
    }
}

async fn worker(
    bm: Rc<Bm>,
    model: Rc<RefCell<Model>>,
    shared: Rc<Vec<PageId>>,
    h: urdr_sim::SimHandle,
    most: usize,
) -> std::result::Result<(), String> {
    let mut mine: Vec<PageId> = Vec::new();
    for _ in 0..OPS {
        let roll = h.random_below(100);
        if roll < 25 || mine.is_empty() {
            let v = model.borrow_mut().bump();
            let mut p = bm.allocate().await.map_err(|e| format!("allocate: {e}"))?;
            let id = p.id();
            fill(p.bytes_mut(), id, v);
            drop(p);
            model.borrow_mut().pages.insert(id, v);
            mine.push(id);
        } else if roll < 35 {
            let id = mine.swap_remove(h.random_below(mine.len() as u64) as usize);
            model.borrow_mut().pages.remove(&id);
            bm.free(id).await.map_err(|e| format!("free {id}: {e}"))?;
        } else if roll < 60 {
            let id = mine[h.random_below(mine.len() as u64) as usize];
            let mut p = bm
                .fix_exclusive(id)
                .await
                .map_err(|e| format!("fix {id}: {e}"))?;
            let old = model.borrow().pages[&id];
            if p.is_checked() {
                if !model.borrow().marked.contains(&(id, old)) {
                    return Err(format!(
                        "{id} is marked as checked under a latch, but nobody checked version {old}"
                    ));
                }
                model.borrow_mut().marks_seen += 1;
            }
            let v = model.borrow_mut().bump();
            fill(p.bytes_mut(), id, v);
            if p.is_checked() {
                return Err(format!("{id} kept its checked mark through a change"));
            }
            if h.random_below(2) == 0 {
                // Marked under the latch: the mark ends with the latch, so
                // version `v` is not recorded as marked.
                p.mark_checked();
            }
            drop(p);
            model.borrow_mut().pages.insert(id, v);
        } else if roll < 80 {
            let id = mine[h.random_below(mine.len() as u64) as usize];
            check_page(&bm, &model, id, h.random_below(3)).await?;
        } else if roll < 97 {
            let id = shared[h.random_below(shared.len() as u64) as usize];
            check_page(&bm, &model, id, h.random_below(3)).await?;
        } else {
            bm.flush_all().await.map_err(|e| format!("flush: {e}"))?;
        }
        if bm.resident() > most {
            return Err(format!("{} pages resident", bm.resident()));
        }
        if h.random_below(4) == 0 {
            h.sleep(Duration::from_micros(h.random_below(50))).await;
        }
    }
    Ok(())
}

/// Reads pages by any ID there may be, as a task does that follows an old
/// pointer in a tree: the page may be freed or allocated anew meanwhile.
async fn stale_reader(
    bm: Rc<BufferManager<PageStore<SimFs>>>,
    h: SimHandle,
    done: Rc<Cell<bool>>,
) -> std::result::Result<(), String> {
    while !done.get() {
        let id = PageId(1 + h.random_below(4 * SHARED));
        match bm.read(id, |_| ()).await {
            Ok(())
            | Err(
                StorageError::PageNotAllocated(_)
                | StorageError::PageNotWritten(_)
                | StorageError::ReservedPage(_)
                | StorageError::PageOutOfRange(_),
            ) => {}
            Err(e) => return Err(format!("reading {id} by an old pointer: {e}")),
        }
        h.sleep(Duration::from_micros(h.random_below(20))).await;
    }
    Ok(())
}

fn sim_workload(sim: &mut Sim, capacity: usize) -> std::result::Result<(), String> {
    workload(sim, capacity, 0)
}

/// Runs [`TASKS`] workers beside `stale` readers with old pointers.
fn workload(sim: &mut Sim, capacity: usize, stale: usize) -> std::result::Result<(), String> {
    let h = sim.handle();
    h.set_no_await_check(held_latches);
    let fs = sim.fs();
    let store = h
        .block_on(PageStore::create(
            &fs,
            Path::new("/db/data.urdr"),
            *b"bufmgr-sim-test!",
        ))
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let bm = Rc::new(
        BufferManager::new(
            store,
            NoLog,
            BufferConfig {
                capacity,
                max_pages: 4096,
            },
        )
        .map_err(|e| e.to_string())?,
    );
    let model = Rc::new(RefCell::new(Model::default()));
    // Shared pages, read by every task; written once here.
    let shared = h
        .block_on({
            let (bm, model) = (Rc::clone(&bm), Rc::clone(&model));
            async move {
                let mut ids = Vec::new();
                for _ in 0..SHARED {
                    let v = model.borrow_mut().bump();
                    let mut p = bm.allocate().await?;
                    let id = p.id();
                    fill(p.bytes_mut(), id, v);
                    drop(p);
                    model.borrow_mut().pages.insert(id, v);
                    ids.push(id);
                }
                bm.flush_all().await?;
                Ok::<_, StorageError>(ids)
            }
        })
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let shared = Rc::new(shared);
    let tasks: Vec<_> = (0..TASKS)
        .map(|_| {
            h.spawn(worker(
                Rc::clone(&bm),
                Rc::clone(&model),
                Rc::clone(&shared),
                h.clone(),
                // Every task may bring in one page of its own at once.
                capacity + TASKS as usize + stale,
            ))
        })
        .collect();
    let done = Rc::new(Cell::new(false));
    let readers: Vec<_> = (0..stale)
        .map(|_| h.spawn(stale_reader(Rc::clone(&bm), h.clone(), Rc::clone(&done))))
        .collect();
    for t in tasks {
        h.block_on(t).map_err(|e| e.to_string())??;
    }
    done.set(true);
    for r in readers {
        h.block_on(r).map_err(|e| e.to_string())??;
    }
    h.block_on({
        let (bm, model) = (Rc::clone(&bm), Rc::clone(&model));
        async move {
            if held_latches() != 0 {
                return Err(format!("{} latches still held", held_latches()));
            }
            bm.flush_all().await.map_err(|e| e.to_string())?;
            if bm.dirty_pages() != 0 {
                return Err(format!("{} pages dirty after flush_all", bm.dirty_pages()));
            }
            if capacity >= 64 && model.borrow().marks_seen == 0 {
                return Err("no read ever found a checked mark".into());
            }
            let pages = model.borrow().pages.clone();
            for (id, v) in pages {
                let mut buf = PageBuf::zeroed();
                bm.backend()
                    .read_page(id, &mut buf)
                    .await
                    .map_err(|e| format!("store {id}: {e}"))?;
                if !holds(buf.as_bytes(), id, v) {
                    return Err(format!("store {id} does not hold version {v}"));
                }
            }
            Ok(())
        }
    })
    .map_err(|e| e.to_string())?
}

fn runs() -> u64 {
    std::env::var(urdr_sim::runner::RUNS_ENV)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100)
}

#[test]
fn simulation_with_8_page_cache() {
    Runner::new("bufmgr_sim_8")
        .runs(runs())
        .run(|sim| sim_workload(sim, 8));
}

#[test]
fn simulation_with_16_page_cache() {
    Runner::new("bufmgr_sim_16")
        .runs(runs())
        .run(|sim| sim_workload(sim, 16));
}

#[test]
fn simulation_with_64_page_cache() {
    Runner::new("bufmgr_sim_64")
        .runs(runs())
        .run(|sim| sim_workload(sim, 64));
}

#[test]
fn simulation_with_whole_data_set_cached() {
    Runner::new("bufmgr_sim_all")
        .runs(runs())
        .run(|sim| sim_workload(sim, 4096));
}

/// A page may be freed, or its ID allocated again, while a task that
/// followed an old pointer to it is loading it.
#[test]
fn simulation_with_readers_that_follow_old_pointers() {
    Runner::new("bufmgr_sim_old_pointers_8")
        .runs(runs())
        .run(|sim| workload(sim, 8, 3));
    Runner::new("bufmgr_sim_old_pointers_64")
        .runs(runs())
        .run(|sim| workload(sim, 64, 3));
}

#[test]
fn simulation_runs_are_deterministic() {
    Runner::new("bufmgr_sim_determinism")
        .runs(20)
        .check_determinism(true)
        .run(|sim| sim_workload(sim, 8));
}
