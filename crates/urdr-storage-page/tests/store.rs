//! Page store behaviour beyond the shared conformance suite: page map
//! groups, file growth and header checks, on the simulated disk.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;
use std::rc::Rc;

use urdr_sim::{FaultConfig, Sim, SimFs};
use urdr_storage_api::{PAGE_SIZE, PageBuf, PageId, PageType, StorageBackend, StorageError};
use urdr_storage_page::PageStore;
use urdr_storage_page::map::{GROUP_PAGES, map_page};

const PATH: &str = "/db/data.urdr";
const DB: [u8; 16] = *b"page-store-test!";

fn sim() -> (Sim, SimFs) {
    let sim = Sim::with_faults(7, FaultConfig::none());
    let fs = sim.fs();
    (sim, fs)
}

fn page(seed: u8) -> PageBuf {
    let mut p = PageBuf::new(PageType::BTreeLeaf);
    p.payload_mut().fill(seed);
    p
}

#[test]
fn allocation_skips_map_pages_and_spans_groups() {
    let (sim, fs) = sim();
    sim.handle()
        .block_on(async {
            let store = PageStore::create(&fs, Path::new(PATH), DB).await.unwrap();
            assert_eq!(store.allocate_page().await.unwrap(), PageId(2));
            let n = 2 * GROUP_PAGES + 10;
            let mut last = PageId(2);
            for _ in 3..n {
                last = store.allocate_page().await.unwrap();
                assert_ne!(last, map_page(1));
                assert_ne!(last, map_page(2));
            }
            // Two map pages were skipped.
            assert_eq!(last.0, n + 1);
            assert_eq!(store.page_count(), n + 2);

            // Write pages in each group, then reopen.
            let ids = [
                PageId(5),
                PageId(GROUP_PAGES + 1),
                PageId(2 * GROUP_PAGES + 3),
            ];
            for (i, id) in ids.iter().enumerate() {
                store.write_page(*id, &mut page(i as u8)).await.unwrap();
            }
            store.free_page(PageId(GROUP_PAGES + 7)).await.unwrap();
            store.sync().await.unwrap();
            drop(store);

            let store = PageStore::open(&fs, Path::new(PATH)).await.unwrap();
            assert_eq!(store.page_count(), n + 2);
            for (i, id) in ids.iter().enumerate() {
                let mut buf = PageBuf::zeroed();
                store.read_page(*id, &mut buf).await.unwrap();
                assert_eq!(buf.payload(), page(i as u8).payload());
            }
            for id in [map_page(0), map_page(1), map_page(2)] {
                let mut buf = PageBuf::zeroed();
                assert!(matches!(
                    store.read_page(id, &mut buf).await,
                    Err(StorageError::ReservedPage(_))
                ));
            }
            // The freed page is reused first.
            assert_eq!(
                store.allocate_page().await.unwrap(),
                PageId(GROUP_PAGES + 7)
            );
        })
        .unwrap();
}

#[test]
fn file_grows_in_steps() {
    let (sim, fs) = sim();
    sim.handle()
        .block_on(async {
            let store = PageStore::create(&fs, Path::new(PATH), DB).await.unwrap();
            let disk = fs.disk();
            let start = disk.len(PATH).unwrap();
            assert_eq!(start, 1024 * 1024);
            let mut id = PageId(0);
            for _ in 0..300 {
                id = store.allocate_page().await.unwrap();
            }
            store.write_page(id, &mut page(1)).await.unwrap();
            let len = disk.len(PATH).unwrap();
            assert!(len >= (id.0 + 1) * PAGE_SIZE as u64);
            assert_eq!(len % PAGE_SIZE as u64, 0);
            assert!(len > start);
        })
        .unwrap();
}

#[test]
fn trim_gives_back_the_room_grown_ahead() {
    let (sim, fs) = sim();
    sim.handle()
        .block_on(async {
            let store = PageStore::create(&fs, Path::new(PATH), DB).await.unwrap();
            let disk = fs.disk();
            let mut ids = Vec::new();
            for n in 0..300u32 {
                let id = store.allocate_page().await.unwrap();
                store.write_page(id, &mut page(n as u8)).await.unwrap();
                ids.push(id);
            }
            store.sync().await.unwrap();
            let used = store.page_count() * PAGE_SIZE as u64;
            assert!(disk.len(PATH).unwrap() > used);
            store.trim().await.unwrap();
            assert_eq!(disk.len(PATH).unwrap(), used);
            // Trimming again changes nothing; the file grows again when needed.
            store.trim().await.unwrap();
            assert_eq!(disk.len(PATH).unwrap(), used);
            let id = store.allocate_page().await.unwrap();
            store.write_page(id, &mut page(7)).await.unwrap();
            store.sync().await.unwrap();
            assert!(disk.len(PATH).unwrap() > used);
            drop(store);

            let store = PageStore::open(&fs, Path::new(PATH)).await.unwrap();
            let mut buf = PageBuf::zeroed();
            for (n, id) in ids.iter().enumerate() {
                store.read_page(*id, &mut buf).await.unwrap();
                assert_eq!(buf.payload()[0], n as u8);
            }
            store.read_page(id, &mut buf).await.unwrap();
            assert_eq!(buf.payload()[0], 7);
        })
        .unwrap();
}

#[test]
fn opening_a_damaged_or_foreign_file_fails() {
    let (sim, fs) = sim();
    sim.handle()
        .block_on(async {
            drop(PageStore::create(&fs, Path::new(PATH), DB).await.unwrap());
            let disk = fs.disk();
            // Creating over an existing file is refused.
            assert!(PageStore::create(&fs, Path::new(PATH), DB).await.is_err());
            // A damaged file header.
            let mut p0 = disk.read(PATH, 0, PAGE_SIZE).await.unwrap();
            p0[100] ^= 1;
            disk.write(PATH, 0, &p0).await.unwrap();
            assert!(matches!(
                PageStore::open(&fs, Path::new(PATH)).await,
                Err(StorageError::ChecksumMismatch { .. })
            ));
            // Not a database at all.
            disk.write(PATH, 0, &vec![0u8; PAGE_SIZE]).await.unwrap();
            assert!(matches!(
                PageStore::open(&fs, Path::new(PATH)).await,
                Err(StorageError::BadMagic)
            ));
        })
        .unwrap();
}

/// `write_pages` writes a run of pages as `write_page` writes each, across
/// a map page and file growth, and writes nothing if one of them is not
/// allocated.
#[test]
fn runs_of_pages_are_written_at_once() {
    let (sim, fs) = sim();
    sim.handle()
        .block_on(async {
            let store = PageStore::create(&fs, Path::new(PATH), DB).await.unwrap();
            assert!(store.max_pages_per_write() > 1);
            // Pages allocate in order, skipping map pages: collect runs of
            // consecutive IDs.
            let mut ids = Vec::new();
            for _ in 0..(GROUP_PAGES + 200) {
                ids.push(store.allocate_page().await.unwrap());
            }
            let mut runs: Vec<Vec<PageId>> = Vec::new();
            for &id in &ids {
                match runs.last_mut() {
                    Some(r)
                        if r.last().unwrap().0 + 1 == id.0
                            && r.len() < store.max_pages_per_write() =>
                    {
                        r.push(id);
                    }
                    _ => runs.push(vec![id]),
                }
            }
            assert!(runs.len() < ids.len() / 4, "{} runs", runs.len());
            for run in &runs {
                let mut bufs: Vec<PageBuf> = run.iter().map(|id| page(id.0 as u8)).collect();
                store.write_pages(run[0], &mut bufs).await.unwrap();
            }
            store.sync().await.unwrap();
            drop(store);
            let store = PageStore::open(&fs, Path::new(PATH)).await.unwrap();
            for &id in &ids {
                let mut buf = PageBuf::zeroed();
                store.read_page(id, &mut buf).await.unwrap();
                assert!(buf.payload().iter().all(|&b| b == id.0 as u8), "{id}");
            }
            // A run with a freed page in it fails and writes none.
            let (a, b) = (ids[10], ids[11]);
            assert_eq!(a.0 + 1, b.0);
            store.free_page(b).await.unwrap();
            let mut bufs = vec![page(0xAA), page(0xAA)];
            assert!(matches!(
                store.write_pages(a, &mut bufs).await,
                Err(StorageError::PageNotAllocated(id)) if id == b
            ));
            let mut buf = PageBuf::zeroed();
            store.read_page(a, &mut buf).await.unwrap();
            assert!(buf.payload().iter().all(|&x| x == a.0 as u8));
        })
        .unwrap();
}

#[test]
fn writes_that_grow_the_file_at_once_keep_each_other() {
    // Writes past the end of the file grow it first. Two growths in
    // flight could land in either order, and a shorter one landing last
    // would cut off the pages the other write had put past it. The disk
    // here takes 10 to 200 µs per operation, so writes started together
    // finish in any order.
    for seed in 0..40 {
        let sim = Sim::with_faults(seed, FaultConfig::default());
        let fs = sim.fs();
        let h = sim.handle();
        h.block_on(async {
            let store = Rc::new(PageStore::create(&fs, Path::new(PATH), DB).await.unwrap());
            let mut ids = Vec::new();
            for _ in 0..3000 {
                ids.push(store.allocate_page().await.unwrap());
            }
            // Pages and runs spread over 24 MiB, written all at once.
            let mut firsts: Vec<usize> = (0..16)
                .map(|_| usize::try_from(h.random_below(ids.len() as u64 - 4)).unwrap())
                .collect();
            firsts.sort_unstable();
            firsts.dedup_by(|a, b| *a < *b + 4);
            let tasks: Vec<_> = firsts
                .iter()
                .enumerate()
                .map(|(i, &at)| {
                    let store = Rc::clone(&store);
                    // A run of up to 4 consecutive pages, or one page.
                    let run: Vec<PageId> = ids[at..at + 4]
                        .iter()
                        .copied()
                        .take_while(|id| id.0 < ids[at].0 + 4)
                        .take(if i % 2 == 0 { 4 } else { 1 })
                        .collect();
                    h.spawn(async move {
                        let mut bufs: Vec<PageBuf> =
                            run.iter().map(|id| page(id.0 as u8)).collect();
                        store.write_pages(run[0], &mut bufs).await.unwrap();
                        run
                    })
                })
                .collect();
            let mut written = Vec::new();
            for t in tasks {
                written.extend(t.await);
            }
            for id in written {
                let mut buf = PageBuf::zeroed();
                store
                    .read_page(id, &mut buf)
                    .await
                    .unwrap_or_else(|e| panic!("seed {seed}, {id}: {e}"));
                assert!(
                    buf.payload().iter().all(|&b| b == id.0 as u8),
                    "seed {seed}, {id}"
                );
            }
        })
        .unwrap();
    }
}
