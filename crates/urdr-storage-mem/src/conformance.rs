//! The shared conformance suite for [`StorageBackend`] implementations.
//!
//! Every backend (this crate's [`MemBackend`](crate::MemBackend) and the page
//! store in `urdr-storage-page`) must pass every case here. A backend plugs
//! in through [`Harness`], and [`backend_conformance_tests!`] turns each case
//! into its own `#[test]`.
//!
//! The cases are async. The test crate supplies the function that drives a
//! future to completion: a trivial poller for the in-memory backend, the
//! `urdr-sim` executor for disk backends.
//!
//! This module is test support. Its cases panic when a backend breaks the
//! contract, which is how a failing test reports.

use std::future::Future;

use urdr_storage_api::{
    Lsn, PAGE_PAYLOAD_SIZE, PageBuf, PageId, PageType, StorageBackend, StorageError,
};

/// Connects a backend to the conformance suite.
pub trait Harness {
    /// The backend under test.
    type Backend: StorageBackend;

    /// Creates a new, empty backend.
    fn create(&mut self) -> impl Future<Output = Self::Backend>;

    /// Closes `backend` cleanly and opens it again from its storage.
    /// Everything written before the last completed `sync` must survive.
    fn reopen(&mut self, backend: Self::Backend) -> impl Future<Output = Self::Backend>;

    /// Flips bit `bit` (counted from the start of the page) of the stored
    /// copy of page `id`, as a failing disk would. The page has been written
    /// and synced.
    fn corrupt(
        &mut self,
        backend: &Self::Backend,
        id: PageId,
        bit: usize,
    ) -> impl Future<Output = ()>;
}

/// Builds a page whose payload is derived from `seed`, so each page's
/// contents are distinct and checkable.
pub fn patterned_page(page_type: PageType, lsn: u64, seed: u64) -> PageBuf {
    let mut page = PageBuf::new(page_type);
    page.set_lsn(Lsn(lsn));
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    for byte in page.payload_mut() {
        // xorshift64: cheap, deterministic filler.
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *byte = x as u8;
    }
    page
}

fn assert_err<T: std::fmt::Debug>(
    result: urdr_storage_api::Result<T>,
    check: impl FnOnce(&StorageError) -> bool,
    what: &str,
) {
    match result {
        Err(ref e) if check(e) => {}
        other => panic!("{what}: unexpected result {other:?}"),
    }
}

async fn must<T>(fut: impl Future<Output = urdr_storage_api::Result<T>>, what: &str) -> T {
    match fut.await {
        Ok(v) => v,
        Err(e) => panic!("{what}: {e}"),
    }
}

/// A new backend holds only page 0, which callers cannot touch.
pub async fn new_backend_is_empty<H: Harness>(h: &mut H) {
    let b = h.create().await;
    assert_eq!(b.page_count(), 1, "a new backend holds only page 0");
    let mut buf = PageBuf::zeroed();
    assert_err(
        b.read_page(PageId::FILE_HEADER, &mut buf).await,
        |e| matches!(e, StorageError::ReservedPage(_)),
        "reading page 0",
    );
    let mut page = patterned_page(PageType::BTreeLeaf, 1, 1);
    assert_err(
        b.write_page(PageId::FILE_HEADER, &mut page).await,
        |e| matches!(e, StorageError::ReservedPage(_)),
        "writing page 0",
    );
    assert_err(
        b.free_page(PageId::FILE_HEADER).await,
        |e| matches!(e, StorageError::ReservedPage(_)),
        "freeing page 0",
    );
}

/// Allocation never returns page 0, never returns a live page twice, and
/// grows the page count.
pub async fn allocate_returns_distinct_pages<H: Harness>(h: &mut H) {
    let b = h.create().await;
    let mut seen = std::collections::BTreeSet::new();
    for i in 0..100 {
        let id = must(b.allocate_page(), "allocate").await;
        assert_ne!(id, PageId::FILE_HEADER, "allocation {i} returned page 0");
        assert!(seen.insert(id), "allocation {i} returned live {id} twice");
        assert!(id.0 < b.page_count(), "{id} is not below page_count");
    }
    assert!(b.page_count() >= 101);
}

/// Reading an allocated page that was never written fails.
pub async fn unwritten_page_is_not_readable<H: Harness>(h: &mut H) {
    let b = h.create().await;
    let id = must(b.allocate_page(), "allocate").await;
    let mut buf = PageBuf::zeroed();
    assert_err(
        b.read_page(id, &mut buf).await,
        |e| matches!(e, StorageError::PageNotWritten(p) if *p == id),
        "reading an unwritten page",
    );
}

/// A written page reads back byte for byte with its header.
pub async fn write_then_read_round_trips<H: Harness>(h: &mut H) {
    let b = h.create().await;
    let id = must(b.allocate_page(), "allocate").await;
    let mut page = patterned_page(PageType::BTreeLeaf, 77, 5);
    let payload: Vec<u8> = page.payload().to_vec();
    must(b.write_page(id, &mut page), "write").await;
    assert!(
        page.verify(id, urdr_storage_api::ChecksumAlgorithm::Crc32c)
            .is_ok(),
        "write_page must leave the sealed bytes in the buffer"
    );
    let mut buf = PageBuf::zeroed();
    let header = must(b.read_page(id, &mut buf), "read").await;
    assert_eq!(header.page_id, id);
    assert_eq!(header.page_type, PageType::BTreeLeaf);
    assert_eq!(header.lsn, Lsn(77));
    assert_eq!(buf.payload(), &payload[..]);
    assert_eq!(buf.as_bytes(), page.as_bytes());
}

/// The latest write wins.
pub async fn overwrite_returns_latest<H: Harness>(h: &mut H) {
    let b = h.create().await;
    let id = must(b.allocate_page(), "allocate").await;
    for version in 1..=5u64 {
        let mut page = patterned_page(PageType::Overflow, version, version);
        must(b.write_page(id, &mut page), "write").await;
        let mut buf = PageBuf::zeroed();
        let header = must(b.read_page(id, &mut buf), "read").await;
        assert_eq!(header.lsn, Lsn(version));
        assert_eq!(buf.payload(), page.payload());
    }
}

/// Many pages keep their own contents.
pub async fn pages_are_independent<H: Harness>(h: &mut H) {
    let b = h.create().await;
    let mut ids = Vec::new();
    for i in 0..64u64 {
        let id = must(b.allocate_page(), "allocate").await;
        let mut page = patterned_page(PageType::BTreeInner, i, id.0);
        must(b.write_page(id, &mut page), "write").await;
        ids.push(id);
    }
    for (i, id) in ids.iter().enumerate().rev() {
        let mut buf = PageBuf::zeroed();
        let header = must(b.read_page(*id, &mut buf), "read").await;
        assert_eq!(header.lsn, Lsn(i as u64));
        assert_eq!(
            buf.payload(),
            patterned_page(PageType::BTreeInner, 0, id.0).payload(),
            "{id} holds another page's data"
        );
    }
}

/// A freed page cannot be read, written or freed again.
pub async fn freed_page_is_not_accessible<H: Harness>(h: &mut H) {
    let b = h.create().await;
    let id = must(b.allocate_page(), "allocate").await;
    let mut page = patterned_page(PageType::BTreeLeaf, 1, 1);
    must(b.write_page(id, &mut page), "write").await;
    must(b.free_page(id), "free").await;
    let mut buf = PageBuf::zeroed();
    assert_err(
        b.read_page(id, &mut buf).await,
        |e| matches!(e, StorageError::PageNotAllocated(p) if *p == id),
        "reading a freed page",
    );
    assert_err(
        b.write_page(id, &mut page).await,
        |e| matches!(e, StorageError::PageNotAllocated(p) if *p == id),
        "writing a freed page",
    );
    assert_err(
        b.free_page(id).await,
        |e| matches!(e, StorageError::PageNotAllocated(p) if *p == id),
        "freeing a page twice",
    );
}

/// A reused page ID starts unwritten: old contents never leak.
pub async fn reused_page_starts_unwritten<H: Harness>(h: &mut H) {
    let b = h.create().await;
    let mut ids = Vec::new();
    for i in 0..8u64 {
        let id = must(b.allocate_page(), "allocate").await;
        let mut page = patterned_page(PageType::BTreeLeaf, i, i);
        must(b.write_page(id, &mut page), "write").await;
        ids.push(id);
    }
    for id in &ids {
        must(b.free_page(*id), "free").await;
    }
    let count = b.page_count();
    for _ in 0..8 {
        let id = must(b.allocate_page(), "allocate").await;
        let mut buf = PageBuf::zeroed();
        assert_err(
            b.read_page(id, &mut buf).await,
            |e| matches!(e, StorageError::PageNotWritten(p) if *p == id),
            "reading a reused page before writing it",
        );
    }
    assert!(b.page_count() >= count, "page_count never shrinks");
}

/// Pages past the end are out of range.
pub async fn out_of_range_page_is_refused<H: Harness>(h: &mut H) {
    let b = h.create().await;
    let _ = must(b.allocate_page(), "allocate").await;
    let past = PageId(b.page_count() + 10);
    let mut buf = PageBuf::zeroed();
    assert_err(
        b.read_page(past, &mut buf).await,
        |e| matches!(e, StorageError::PageOutOfRange(_)),
        "reading past the end",
    );
    let mut page = patterned_page(PageType::BTreeLeaf, 1, 1);
    assert_err(
        b.write_page(past, &mut page).await,
        |e| matches!(e, StorageError::PageOutOfRange(_)),
        "writing past the end",
    );
    assert_err(
        b.free_page(past).await,
        |e| matches!(e, StorageError::PageOutOfRange(_)),
        "freeing past the end",
    );
    assert_err(
        b.read_page(PageId(u64::MAX), &mut buf).await,
        |e| matches!(e, StorageError::PageOutOfRange(_)),
        "reading page u64::MAX",
    );
}

/// A corrupted page is reported, never returned as data (invariant 2).
pub async fn corrupted_page_is_detected<H: Harness>(h: &mut H) {
    let b = h.create().await;
    let id = must(b.allocate_page(), "allocate").await;
    // Bits in the checksum, the header and the payload.
    for bit in [0usize, 40, 70, 300, PAGE_PAYLOAD_SIZE * 8 + 255] {
        let mut page = patterned_page(PageType::BTreeLeaf, 3, bit as u64);
        must(b.write_page(id, &mut page), "write").await;
        must(b.sync(), "sync").await;
        h.corrupt(&b, id, bit).await;
        let mut buf = PageBuf::zeroed();
        assert_err(
            b.read_page(id, &mut buf).await,
            |e| matches!(e, StorageError::ChecksumMismatch { page, .. } if *page == id),
            "reading a corrupted page",
        );
    }
}

/// Synced pages, allocations and frees survive a clean reopen.
pub async fn synced_state_survives_reopen<H: Harness>(h: &mut H) {
    let b = h.create().await;
    let mut kept = Vec::new();
    for i in 0..16u64 {
        let id = must(b.allocate_page(), "allocate").await;
        let mut page = patterned_page(PageType::Overflow, i + 1, id.0);
        must(b.write_page(id, &mut page), "write").await;
        kept.push((id, i + 1));
    }
    let freed = kept.split_off(12);
    for (id, _) in &freed {
        must(b.free_page(*id), "free").await;
    }
    must(b.sync(), "sync").await;
    let count = b.page_count();

    let b = h.reopen(b).await;
    assert_eq!(b.page_count(), count, "page_count after reopen");
    for (id, lsn) in &kept {
        let mut buf = PageBuf::zeroed();
        let header = must(b.read_page(*id, &mut buf), "read after reopen").await;
        assert_eq!(header.lsn, Lsn(*lsn));
        assert_eq!(
            buf.payload(),
            patterned_page(PageType::Overflow, 0, id.0).payload()
        );
    }
    for (id, _) in &freed {
        let mut buf = PageBuf::zeroed();
        assert_err(
            b.read_page(*id, &mut buf).await,
            |e| matches!(e, StorageError::PageNotAllocated(_)),
            "reading a page freed before reopen",
        );
    }
}

/// Generates one `#[test]` per conformance case.
///
/// `$harness` is an expression that builds a fresh [`Harness`]; `$run` is a
/// function or closure that drives a `Future<Output = ()>` to completion.
///
/// ```text
/// urdr_storage_mem::backend_conformance_tests!(MemHarness, run_ready);
/// ```
#[macro_export]
macro_rules! backend_conformance_tests {
    ($harness:expr, $run:expr) => {
        $crate::backend_conformance_tests!(@cases $harness, $run;
            new_backend_is_empty,
            allocate_returns_distinct_pages,
            unwritten_page_is_not_readable,
            write_then_read_round_trips,
            overwrite_returns_latest,
            pages_are_independent,
            freed_page_is_not_accessible,
            reused_page_starts_unwritten,
            out_of_range_page_is_refused,
            corrupted_page_is_detected,
            synced_state_survives_reopen,
        );
    };
    (@cases $harness:expr, $run:expr; $($case:ident),* $(,)?) => {
        $(
            #[test]
            fn $case() {
                let mut harness = $harness;
                ($run)($crate::conformance::$case(&mut harness));
            }
        )*
    };
}
