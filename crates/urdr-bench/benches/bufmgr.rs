//! Buffer manager hit path (P0-18).
//!
//! Measures one page access when the page is already cached, for each way
//! of accessing it: an optimistic `read`, a shared fix and an exclusive
//! fix. A miss (read from the in-memory backend, with an eviction) is
//! measured next to them for scale. The pages live in `MemBackend`, so the
//! miss cost is the buffer manager's own work plus a page copy, not disk
//! latency.

use std::future::Future;
use std::hint::black_box;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use criterion::{Criterion, criterion_group, criterion_main};
use urdr_bufmgr::{BufferConfig, BufferManager, NoLog};
use urdr_storage_api::{PageId, PageType};
use urdr_storage_mem::MemBackend;

/// Runs a future that never waits: every access below completes on its
/// first poll, because `MemBackend` answers at once.
fn now<T>(f: impl Future<Output = T>) -> T {
    let mut f = pin!(f);
    match f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("benchmark access had to wait"),
    }
}

fn manager(capacity: usize, pages: u64) -> (BufferManager<MemBackend>, Vec<PageId>) {
    let bm = BufferManager::new(
        MemBackend::new(),
        NoLog,
        BufferConfig {
            capacity,
            max_pages: 4096,
        },
    )
    .expect("buffer manager");
    let ids = (0..pages)
        .map(|n| {
            let mut p = now(bm.allocate()).expect("allocate");
            let bytes = p.bytes_mut();
            bytes[6] = PageType::BTreeLeaf as u8;
            bytes[64] = n as u8;
            p.id()
        })
        .collect();
    now(bm.flush_all()).expect("flush");
    (bm, ids)
}

fn hit_path(c: &mut Criterion) {
    let mut group = c.benchmark_group("bufmgr");
    // 64 cached pages, visited in turn so the hand never evicts.
    let (bm, ids) = manager(128, 64);
    let mut i = 0usize;
    let mut next = || {
        i = (i + 1) % ids.len();
        ids[i]
    };
    group.bench_function("hit/read", |b| {
        b.iter(|| now(bm.read(next(), |p| black_box(p[64]))).expect("read"));
    });
    group.bench_function("hit/fix_shared", |b| {
        b.iter(|| {
            let p = now(bm.fix_shared(next())).expect("fix");
            black_box(p.bytes()[64])
        });
    });
    group.bench_function("hit/fix_exclusive", |b| {
        b.iter(|| {
            let p = now(bm.fix_exclusive(next())).expect("fix");
            black_box(p.bytes()[64])
        });
    });
    // 64 pages through an 8-page cache: nearly every access is a miss.
    let (bm, ids) = manager(8, 64);
    let mut i = 0usize;
    group.bench_function("miss/read", |b| {
        b.iter(|| {
            i = (i + 1) % ids.len();
            now(bm.read(ids[i], |p| black_box(p[64]))).expect("read")
        });
    });
    group.finish();
}

criterion_group!(benches, hit_path);
criterion_main!(benches);
