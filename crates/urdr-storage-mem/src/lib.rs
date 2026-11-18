//! In-memory storage backend used by query work and tests.
//!
//! [`MemBackend`] implements [`StorageBackend`] entirely in memory. It
//! stores sealed pages exactly as a disk backend would, and verifies them on
//! every read, so the page format is exercised even without a disk. Every
//! future it returns is ready immediately, so it runs under any executor.
//!
//! With the `conformance` feature, the [`conformance`] module provides the
//! shared test suite that every `StorageBackend` must pass.
//!
//! Layer: 3. See `ARCHITECTURE.md` for what this crate may depend on.
#![forbid(unsafe_code)]

#[cfg(feature = "conformance")]
pub mod conformance;

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard};

use urdr_storage_api::{
    ChecksumAlgorithm, FileHeader, PageBuf, PageHeader, PageId, Result, StorageBackend,
    StorageError,
};

#[derive(Debug)]
enum Slot {
    /// Page 0, owned by the backend.
    Reserved,
    /// Never allocated, or freed.
    Free,
    /// Allocated but never written.
    Allocated,
    /// Allocated and written; holds the sealed bytes.
    Written(PageBuf),
}

#[derive(Debug)]
struct State {
    slots: Vec<Slot>,
    /// Free page IDs, reused lowest first so behaviour is deterministic.
    free: BTreeSet<u64>,
}

/// A [`StorageBackend`] that keeps every page in memory.
///
/// Freed page IDs are reused lowest first. [`sync`](StorageBackend::sync)
/// does nothing: memory is the backend's only storage, so it offers no
/// durability across process restarts.
#[derive(Debug)]
pub struct MemBackend {
    header: FileHeader,
    state: Mutex<State>,
}

impl MemBackend {
    /// Creates an empty backend holding only the reserved file header page.
    pub fn new() -> Self {
        Self::with_database_id([0; 16])
    }

    /// Creates an empty backend with the given database ID.
    pub fn with_database_id(database_id: [u8; 16]) -> Self {
        Self {
            header: FileHeader::new(database_id),
            state: Mutex::new(State {
                slots: vec![Slot::Reserved],
                free: BTreeSet::new(),
            }),
        }
    }

    /// The file header this backend reports.
    pub fn file_header(&self) -> &FileHeader {
        &self.header
    }

    /// Fault injection: flips one bit of a written page in place, as a
    /// failing disk would. `bit` counts from the start of the page and wraps
    /// at the page size. Returns an error if the page has not been written.
    pub fn inject_bit_flip(&self, id: PageId, bit: usize) -> Result<()> {
        let mut state = self.lock();
        match Self::slot_mut(&mut state, id)? {
            Slot::Written(page) => {
                let bit = bit % (urdr_storage_api::PAGE_SIZE * 8);
                page.as_bytes_mut()[bit / 8] ^= 1 << (bit % 8);
                Ok(())
            }
            Slot::Allocated => Err(StorageError::PageNotWritten(id)),
            Slot::Free => Err(StorageError::PageNotAllocated(id)),
            Slot::Reserved => Err(StorageError::ReservedPage(id)),
        }
    }

    fn checksum(&self) -> ChecksumAlgorithm {
        self.header.checksum
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A poisoned lock means another thread panicked mid-operation. Every
        // operation leaves the state consistent before it can panic, so the
        // data is still usable.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn slot_mut(state: &mut State, id: PageId) -> Result<&mut Slot> {
        let index = usize::try_from(id.0).map_err(|_| StorageError::PageOutOfRange(id))?;
        state
            .slots
            .get_mut(index)
            .ok_or(StorageError::PageOutOfRange(id))
    }

    fn read_sync(&self, id: PageId, buf: &mut PageBuf) -> Result<PageHeader> {
        let mut state = self.lock();
        match Self::slot_mut(&mut state, id)? {
            Slot::Written(page) => buf.copy_from(page),
            Slot::Allocated => return Err(StorageError::PageNotWritten(id)),
            Slot::Free => return Err(StorageError::PageNotAllocated(id)),
            Slot::Reserved => return Err(StorageError::ReservedPage(id)),
        }
        drop(state);
        buf.verify(id, self.checksum())
    }

    fn write_sync(&self, id: PageId, buf: &mut PageBuf) -> Result<()> {
        let algorithm = self.checksum();
        let mut state = self.lock();
        let slot = Self::slot_mut(&mut state, id)?;
        match slot {
            Slot::Written(_) | Slot::Allocated => {
                buf.seal(id, algorithm);
                *slot = Slot::Written(buf.clone());
                Ok(())
            }
            Slot::Free => Err(StorageError::PageNotAllocated(id)),
            Slot::Reserved => Err(StorageError::ReservedPage(id)),
        }
    }

    fn allocate_sync(&self) -> Result<PageId> {
        let mut state = self.lock();
        if let Some(id) = state.free.pop_first() {
            let slot = Self::slot_mut(&mut state, PageId(id))?;
            *slot = Slot::Allocated;
            return Ok(PageId(id));
        }
        let id = PageId(state.slots.len() as u64);
        state.slots.push(Slot::Allocated);
        Ok(id)
    }

    fn free_sync(&self, id: PageId) -> Result<()> {
        let mut state = self.lock();
        let slot = Self::slot_mut(&mut state, id)?;
        match slot {
            Slot::Written(_) | Slot::Allocated => {
                *slot = Slot::Free;
                state.free.insert(id.0);
                Ok(())
            }
            Slot::Free => Err(StorageError::PageNotAllocated(id)),
            Slot::Reserved => Err(StorageError::ReservedPage(id)),
        }
    }
}

impl Default for MemBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl StorageBackend for MemBackend {
    async fn read_page(&self, id: PageId, buf: &mut PageBuf) -> Result<PageHeader> {
        self.read_sync(id, buf)
    }

    async fn write_page(&self, id: PageId, buf: &mut PageBuf) -> Result<()> {
        self.write_sync(id, buf)
    }

    async fn allocate_page(&self) -> Result<PageId> {
        self.allocate_sync()
    }

    async fn free_page(&self, id: PageId) -> Result<()> {
        self.free_sync(id)
    }

    async fn sync(&self) -> Result<()> {
        Ok(())
    }

    fn page_count(&self) -> u64 {
        self.lock().slots.len() as u64
    }
}
