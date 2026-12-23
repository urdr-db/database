//! The [`StorageBackend`] trait.

use std::future::Future;

use crate::error::Result;
use crate::{PageBuf, PageHeader, PageId};

/// A store of fixed-size pages: the contract between the buffer manager and
/// the in-memory backend (`urdr-storage-mem`) or the page store
/// (`urdr-storage-page`).
///
/// # Async model
///
/// Methods that may do I/O return futures. They are written for the
/// single-threaded, seeded executor in `urdr-sim` and for per-core executors
/// in production, so the futures are not required to be `Send`. Callers must
/// not hold a page latch across an `.await` on these futures.
///
/// # Page lifecycle
///
/// 1. [`allocate_page`](Self::allocate_page) returns an ID that is
///    *allocated but not written*. Reading it returns
///    [`StorageError::PageNotWritten`](crate::StorageError::PageNotWritten).
/// 2. [`write_page`](Self::write_page) seals the buffer (page ID, format
///    version, checksum) and stores it. The page owner sets the page type and
///    LSN before writing.
/// 3. [`read_page`](Self::read_page) fills a buffer and verifies it. A page
///    that fails its checksum or any header check is never returned as valid
///    data (invariant 2).
/// 4. [`free_page`](Self::free_page) returns the page to the backend, which
///    may hand the same ID out again. Reading or writing a freed page fails
///    with [`StorageError::PageNotAllocated`](crate::StorageError::PageNotAllocated).
///
/// Page 0 holds the file header and belongs to the backend: reading,
/// writing or freeing it through this trait fails with
/// [`StorageError::ReservedPage`](crate::StorageError::ReservedPage).
///
/// # Durability
///
/// A write is durable only after a later [`sync`](Self::sync) completes.
/// Until then a crash may lose it, keep it, or tear it. Backends do not
/// order writes; the WAL and buffer manager are responsible for write-ahead
/// ordering.
pub trait StorageBackend {
    /// Reads page `id` into `buf` and verifies it, returning its header.
    fn read_page(&self, id: PageId, buf: &mut PageBuf) -> impl Future<Output = Result<PageHeader>>;

    /// Seals `buf` as page `id` and writes it. On return `buf` holds the
    /// sealed bytes that were written.
    fn write_page(&self, id: PageId, buf: &mut PageBuf) -> impl Future<Output = Result<()>>;

    /// Pages [`write_pages`](Self::write_pages) writes at once at most;
    /// callers pass no more. 1 by default.
    fn max_pages_per_write(&self) -> usize {
        1
    }

    /// Seals and writes `bufs` as the pages from `first` on, one after
    /// the other, as [`write_page`](Self::write_page) does each. A backend
    /// that can (see [`max_pages_per_write`](Self::max_pages_per_write))
    /// checks them all before it starts and writes them at once, which
    /// costs one write's latency rather than one per page. A crash before
    /// the next [`sync`](Self::sync) may lose, keep or tear any of them.
    fn write_pages(&self, first: PageId, bufs: &mut [PageBuf]) -> impl Future<Output = Result<()>> {
        async move {
            for (id, buf) in (first.0..).zip(bufs.iter_mut()) {
                self.write_page(PageId(id), buf).await?;
            }
            Ok(())
        }
    }

    /// Runs of neighbouring pages [`write_runs`](Self::write_runs) writes
    /// at once at most; callers pass no more. 1 by default.
    fn max_runs_per_write(&self) -> usize {
        1
    }

    /// Writes several runs of pages, each given by its first page and its
    /// pages, as [`write_pages`](Self::write_pages) does one. A backend that
    /// can (see [`max_runs_per_write`](Self::max_runs_per_write)) checks
    /// them all before it starts, and writes them without coming back to
    /// the caller in between. After an error, any of them may be written.
    fn write_runs(
        &self,
        runs: &mut [(PageId, &mut [PageBuf])],
    ) -> impl Future<Output = Result<()>> {
        async move {
            for (first, bufs) in runs {
                self.write_pages(*first, bufs).await?;
            }
            Ok(())
        }
    }

    /// Allocates a page and returns its ID. The ID is never
    /// [`PageId::FILE_HEADER`].
    fn allocate_page(&self) -> impl Future<Output = Result<PageId>>;

    /// Frees an allocated page.
    fn free_page(&self, id: PageId) -> impl Future<Output = Result<()>>;

    /// Makes every completed write durable.
    fn sync(&self) -> impl Future<Output = Result<()>>;

    /// One past the highest page ID the backend has ever handed out,
    /// including page 0. This is the size of the database in pages.
    fn page_count(&self) -> u64;
}
