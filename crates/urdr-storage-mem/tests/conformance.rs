//! Runs the shared backend conformance suite against `MemBackend`.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use urdr_storage_api::PageId;
use urdr_storage_mem::MemBackend;
use urdr_storage_mem::conformance::Harness;

struct MemHarness;

impl Harness for MemHarness {
    type Backend = MemBackend;

    async fn create(&mut self) -> MemBackend {
        MemBackend::new()
    }

    async fn reopen(&mut self, backend: MemBackend) -> MemBackend {
        // Memory is the backend's storage, so reopening keeps it as is.
        backend
    }

    async fn corrupt(&mut self, backend: &MemBackend, id: PageId, bit: usize) {
        if let Err(e) = backend.inject_bit_flip(id, bit) {
            panic!("inject_bit_flip({id}, {bit}): {e}");
        }
    }
}

/// Drives a future that never waits. Every `MemBackend` future is ready at
/// once, so a pending poll is a bug.
fn run_ready(fut: impl Future<Output = ()>) {
    let mut fut = pin!(fut);
    let mut cx = Context::from_waker(Waker::noop());
    match fut.as_mut().poll(&mut cx) {
        Poll::Ready(()) => {}
        Poll::Pending => panic!("a MemBackend future returned Pending"),
    }
}

urdr_storage_mem::backend_conformance_tests!(MemHarness, run_ready);
