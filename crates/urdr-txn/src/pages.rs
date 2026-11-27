//! Undo pages and transaction status pages: their layout, how changes to
//! them are logged, and how recovery replays those changes.
//!
//! Both kinds live in the page store next to the B+tree pages and go
//! through the same buffer manager. A change is logged before it is made
//! (the write-ahead rule) as a [`PAGE_WRITE`] record: "write these bytes at
//! this offset of this page". The first change of a page after a checkpoint
//! logs a full image of the page first, so a page torn by a crash is
//! rebuilt from the image and the writes after it. A new page is logged as
//! a full image.

use std::collections::BTreeMap;
use std::rc::Rc;

use urdr_bufmgr::PageWrite;
use urdr_bufmgr::btree::Trees;
use urdr_io::Fs;
use urdr_storage_api::{Lsn, PAGE_SIZE, PageBuf, PageId, PageType, StorageBackend, StorageError};
use urdr_wal::{RecordKind, Recovered, Wal};

use crate::error::{Result, corrupt};

/// A logged write of bytes into an undo or status page.
/// Body: page ID (8), offset (2), the bytes.
pub const PAGE_WRITE: RecordKind = RecordKind(64);

const TYPE_AT: usize = 6;
const LSN_AT: usize = 16;
/// First payload byte (after the 32-byte page header).
const PAYLOAD_AT: usize = 32;

/// Status pages: the first transaction ID of the page, then one 8-byte slot
/// per transaction.
pub(crate) const STATUS_FIRST_AT: usize = PAYLOAD_AT;
pub(crate) const STATUS_SLOTS_AT: usize = PAYLOAD_AT + 8;
/// Transactions per status page.
pub const STATUS_SLOTS: u64 = ((PAGE_SIZE - STATUS_SLOTS_AT) / 8) as u64;

/// Status slot value: no outcome recorded (running, or never finished).
pub(crate) const STATUS_NONE: u64 = 0;
/// Status slot value: aborted. Every other value is a commit timestamp.
pub(crate) const STATUS_ABORTED: u64 = 1;

/// Undo pages: link to the next undo page (8), end of used space (2), then
/// records from [`UNDO_RECORDS_AT`].
pub(crate) const UNDO_NEXT_AT: usize = PAYLOAD_AT;
pub(crate) const UNDO_USED_AT: usize = PAYLOAD_AT + 8;
pub(crate) const UNDO_RECORDS_AT: usize = PAYLOAD_AT + 16;

pub(crate) fn page_lsn(bytes: &[u8; PAGE_SIZE]) -> Lsn {
    Lsn(u64_at(bytes, LSN_AT))
}

pub(crate) fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(a)
}

pub(crate) fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn is_txn_page(bytes: &[u8]) -> bool {
    bytes.len() == PAGE_SIZE
        && (bytes[TYPE_AT] == PageType::Undo as u8 || bytes[TYPE_AT] == PageType::TxnStatus as u8)
}

fn wal_error(e: urdr_wal::WalError) -> StorageError {
    StorageError::Io(std::io::Error::other(format!("write-ahead log: {e}")))
}

/// Logs and makes changes to undo and status pages.
pub(crate) struct PageLog<B: StorageBackend, F: Fs> {
    pub(crate) trees: Rc<Trees<B, F>>,
}

impl<B: StorageBackend, F: Fs> PageLog<B, F> {
    fn wal(&self) -> &Rc<Wal<F>> {
        self.trees.wal()
    }

    fn log_image(
        &self,
        id: PageId,
        bytes: &[u8; PAGE_SIZE],
    ) -> std::result::Result<Lsn, StorageError> {
        let mut body = Vec::with_capacity(8 + PAGE_SIZE);
        body.extend_from_slice(&id.0.to_le_bytes());
        body.extend_from_slice(bytes);
        self.wal()
            .append(RecordKind::PAGE_IMAGE, 0, Lsn::ZERO, &body)
            .map_err(wal_error)
    }

    /// Allocates a page of type `ty`, lets `init` fill its payload, and logs
    /// it as a full image.
    pub(crate) async fn create(
        &self,
        ty: PageType,
        init: impl FnOnce(&mut [u8; PAGE_SIZE]),
    ) -> Result<PageId> {
        let mut page = self.trees.buffers().allocate().await?;
        let id = page.id();
        let bytes = page.bytes_mut();
        bytes[TYPE_AT] = ty as u8;
        init(bytes);
        let lsn = self.log_image(id, page.bytes())?;
        page.set_lsn(lsn);
        Ok(id)
    }

    /// Writes `data` at `offset` of page `id`, logging it first.
    pub(crate) async fn write(&self, id: PageId, offset: usize, data: &[u8]) -> Result<Lsn> {
        let mut page = self.trees.buffers().fix_exclusive(id).await?;
        self.write_latched(&mut page, offset, data)
    }

    /// Like [`write`](Self::write), on a page the caller has latched.
    pub(crate) fn write_latched(
        &self,
        page: &mut PageWrite<'_, B, Rc<Wal<F>>>,
        offset: usize,
        data: &[u8],
    ) -> Result<Lsn> {
        if offset < PAYLOAD_AT || offset + data.len() > PAGE_SIZE || !is_txn_page(page.bytes()) {
            return Err(corrupt(format!(
                "write of {} bytes at {offset} of page {} is out of place",
                data.len(),
                page.id().0
            )));
        }
        if page_lsn(page.bytes()) < self.trees.redo_start() {
            self.log_image(page.id(), page.bytes())?;
        }
        let mut body = Vec::with_capacity(10 + data.len());
        body.extend_from_slice(&page.id().0.to_le_bytes());
        body.extend_from_slice(&(offset as u16).to_le_bytes());
        body.extend_from_slice(data);
        let lsn = self.wal().append(PAGE_WRITE, 0, Lsn::ZERO, &body)?;
        page.bytes_mut()[offset..offset + data.len()].copy_from_slice(data);
        page.set_lsn(lsn);
        Ok(lsn)
    }
}

/// Replays the undo and status page changes in `recovered` into `backend`
/// after a crash, before a buffer manager is started on it. Run it next to
/// [`urdr_bufmgr::btree::recover`]; the two touch different pages, except
/// that a page freed by one may be allocated again by the other: each
/// replay forgets a page where the log frees it.
///
/// Each page starts from its latest full image in the log, or from its copy
/// on disk, and every write newer than the page is applied in log order.
pub async fn recover<B: StorageBackend>(backend: &B, recovered: &Recovered) -> Result<()> {
    let mut pages: BTreeMap<u64, Box<[u8; PAGE_SIZE]>> = BTreeMap::new();
    for r in &recovered.records {
        if r.body.len() < 8 {
            continue;
        }
        let id = u64_at(&r.body, 0);
        match r.kind {
            RecordKind::PAGE_IMAGE if is_txn_page(&r.body[8..]) => {
                let mut page = Box::new([0u8; PAGE_SIZE]);
                page.copy_from_slice(&r.body[8..]);
                page[LSN_AT..LSN_AT + 8].copy_from_slice(&r.lsn.0.to_le_bytes());
                pages.insert(id, page);
            }
            // A freed page's changes so far are void: it is not this
            // module's page until a later image says so, and it may come
            // back as a tree page, which this replay must not overwrite.
            RecordKind::PAGE_FREE => {
                pages.remove(&id);
            }
            PAGE_WRITE => {
                if let std::collections::btree_map::Entry::Vacant(slot) = pages.entry(id) {
                    let mut buf = PageBuf::zeroed();
                    backend.read_page(PageId(id), &mut buf).await.map_err(|e| {
                        corrupt(format!("page {id} has a logged write but no image: {e}"))
                    })?;
                    let mut page = Box::new([0u8; PAGE_SIZE]);
                    page.copy_from_slice(buf.as_bytes());
                    slot.insert(page);
                }
                let Some(page) = pages.get_mut(&id) else {
                    continue;
                };
                if page_lsn(page) >= r.lsn {
                    continue;
                }
                let offset = r
                    .body
                    .get(8..10)
                    .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
                    .ok_or_else(|| corrupt("short page write record"))?;
                let data = &r.body[10..];
                if offset < PAYLOAD_AT || offset + data.len() > PAGE_SIZE {
                    return Err(corrupt("page write record out of range"));
                }
                page[offset..offset + data.len()].copy_from_slice(data);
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
            Err(e) => return Err(e.into()),
        }
    }
    backend.sync().await?;
    Ok(())
}
