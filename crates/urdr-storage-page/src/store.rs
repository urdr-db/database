//! [`PageStore`]: the on-disk [`StorageBackend`].

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard};
use std::task::{Poll, Waker};

use urdr_io::{DirectIo, File, Fs, IoBuf, OpenOptions};
use urdr_storage_api::{
    ChecksumAlgorithm, Features, FileHeader, Lsn, PAGE_SIZE, PageBuf, PageHeader, PageId, Result,
    StorageBackend, StorageError,
};
use urdr_wal::{RecordKind, Recovered, Wal, WalError};

use crate::map::{GROUP_PAGES, Group, PageState, group_of, is_reserved, map_page};

/// The file grows by at least this much at a time.
const MIN_GROWTH: u64 = 1024 * 1024;
/// And by at most this much beyond what is needed.
const MAX_GROWTH: u64 = 64 * 1024 * 1024;

/// Pages one [`StorageBackend::write_pages`] writes at most (256 KiB). A
/// direct write of this size costs little more than one of a single page.
pub const MAX_PAGES_PER_WRITE: usize = 32;

/// Runs of pages one [`StorageBackend::write_runs`] writes at most. The
/// thread that gives them away can do other work until all are written.
pub const MAX_RUNS_PER_WRITE: usize = 256;

#[derive(Debug)]
struct Inner {
    groups: Vec<Group>,
    /// Current length of the data file in bytes.
    file_len: u64,
    /// A task is changing the file's length ([`PageStore::length_change`]).
    resizing: bool,
    /// Tasks waiting to change it after that one.
    resize_waiters: Vec<Waker>,
}

impl Inner {
    fn new(groups: Vec<Group>, file_len: u64) -> Self {
        Self {
            groups,
            file_len,
            resizing: false,
            resize_waiters: Vec::new(),
        }
    }
}

/// The right to change the file's length, held from
/// [`PageStore::length_change`] until it drops, also when the change
/// fails or is abandoned; then the next waiting task may change it.
struct Resizing<'a>(&'a Mutex<Inner>);

impl Drop for Resizing<'_> {
    fn drop(&mut self) {
        let waiters = {
            let mut inner = lock(self.0);
            inner.resizing = false;
            std::mem::take(&mut inner.resize_waiters)
        };
        for w in waiters {
            w.wake();
        }
    }
}

impl Inner {
    fn page_count(&self) -> u64 {
        let last = self.groups.len() as u64 - 1;
        last * GROUP_PAGES + self.groups[last as usize].high_water
    }

    /// The state of `id`, or `PageOutOfRange`.
    fn state(&self, id: PageId) -> Result<PageState> {
        if id.0 >= self.page_count() {
            return Err(StorageError::PageOutOfRange(id));
        }
        let g = &self.groups[group_of(id) as usize];
        Ok(g.get(id.0 % GROUP_PAGES))
    }

    fn set_state(&mut self, id: PageId, state: PageState) {
        let g = &mut self.groups[group_of(id) as usize];
        let index = id.0 % GROUP_PAGES;
        g.set(index, state);
        if state == PageState::Free {
            g.hint = g.hint.min(index);
        }
    }

    /// Hands out the lowest free page, or extends the database by one page.
    fn allocate(&mut self) -> PageId {
        for (n, g) in self.groups.iter_mut().enumerate() {
            if let Some(i) = g.find_free(g.hint, g.high_water) {
                g.set(i, PageState::Allocated);
                g.hint = i + 1;
                return PageId(n as u64 * GROUP_PAGES + i);
            }
            g.hint = g.high_water;
        }
        let mut last = self.groups.len() - 1;
        if self.groups[last].high_water == GROUP_PAGES {
            self.groups.push(Group::new(last as u64 + 1));
            last += 1;
        }
        let g = &mut self.groups[last];
        let mut i = g.high_water;
        while g.get(i) == PageState::Reserved {
            i += 1;
        }
        g.high_water = i + 1;
        g.set(i, PageState::Allocated);
        g.hint = i + 1;
        PageId(last as u64 * GROUP_PAGES + i)
    }
}

/// The on-disk page store: one data file per database.
///
/// Page 0 holds the file header. A page map with two bits per page records
/// which pages are free, allocated or written; see `docs/storage/page-store.md`.
/// Allocation hands out the lowest free page, so freed space is reused
/// before the file grows.
///
/// The map is written by [`sync`](StorageBackend::sync). With a write-ahead
/// log attached ([`create_with_wal`](Self::create_with_wal),
/// [`open_with_wal`](Self::open_with_wal)), every allocate and free is
/// logged, map pages are logged as full images before they are written,
/// and opening replays the log, so the map is exact after any crash.
pub struct PageStore<F: Fs> {
    path: PathBuf,
    file: F::File,
    header: FileHeader,
    inner: Mutex<Inner>,
    wal: Option<Rc<Wal<F>>>,
}

impl<F: Fs> std::fmt::Debug for PageStore<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageStore")
            .field("path", &self.path)
            .field("header", &self.header)
            .finish_non_exhaustive()
    }
}

fn opts(create: bool) -> OpenOptions {
    OpenOptions {
        create,
        direct: DirectIo::Prefer,
    }
}

fn offset(id: PageId) -> Result<u64> {
    id.file_offset().ok_or(StorageError::PageOutOfRange(id))
}

async fn read_raw<Fl: File>(file: &Fl, id: PageId, buf: &mut PageBuf) -> Result<()> {
    let (io, r) = file.read_at(IoBuf::with_len(PAGE_SIZE), offset(id)?).await;
    r?;
    buf.as_bytes_mut()
        .copy_from_slice(&io.as_slice()[..PAGE_SIZE]);
    Ok(())
}

async fn write_raw<Fl: File>(file: &Fl, id: PageId, buf: &PageBuf) -> Result<()> {
    let mut io = IoBuf::with_len(PAGE_SIZE);
    io.as_mut_slice()[..PAGE_SIZE].copy_from_slice(buf.as_bytes());
    let (_, r) = file.write_at(io, offset(id)?).await;
    Ok(r?)
}

fn wal_err(e: WalError) -> StorageError {
    match e {
        WalError::Io(e) => StorageError::Io(e),
        e => StorageError::Io(io::Error::other(format!("write-ahead log: {e}"))),
    }
}

fn page_body(id: PageId) -> [u8; 8] {
    id.0.to_le_bytes()
}

fn body_page(body: &[u8]) -> Option<PageId> {
    Some(PageId(u64::from_le_bytes(body.get(..8)?.try_into().ok()?)))
}

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    // Every update completes before any point that could panic.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl<F: Fs> PageStore<F> {
    /// Creates a new database file at `path`, which must not exist yet, and
    /// makes it durable.
    pub async fn create(fs: &F, path: &Path, database_id: [u8; 16]) -> Result<Self> {
        Self::create_inner(fs, path, database_id, None, Features::default()).await
    }

    /// Like [`create`](Self::create), logging map changes in `wal`.
    pub async fn create_with_wal(
        fs: &F,
        path: &Path,
        database_id: [u8; 16],
        wal: Rc<Wal<F>>,
    ) -> Result<Self> {
        Self::create_inner(fs, path, database_id, Some(wal), Features::default()).await
    }

    /// Like [`create_with_wal`](Self::create_with_wal), recording `features`
    /// in the file header. A layer that writes page types guarded by a
    /// feature flag (such as the undo pages of `urdr-txn`) creates its files
    /// this way, so builds that do not know the feature refuse them.
    pub async fn create_with_features(
        fs: &F,
        path: &Path,
        database_id: [u8; 16],
        wal: Rc<Wal<F>>,
        features: Features,
    ) -> Result<Self> {
        Self::create_inner(fs, path, database_id, Some(wal), features).await
    }

    async fn create_inner(
        fs: &F,
        path: &Path,
        database_id: [u8; 16],
        wal: Option<Rc<Wal<F>>>,
        features: Features,
    ) -> Result<Self> {
        let file = fs.open(path, opts(true)).await?;
        if file.size().await? != 0 {
            return Err(StorageError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} already holds data", path.display()),
            )));
        }
        let mut header = FileHeader::new(database_id);
        header.features = features;
        header.features.check_open(true)?;
        let mut page = PageBuf::zeroed();
        header.encode_into(&mut page);
        file.set_len(MIN_GROWTH).await?;
        write_raw(&file, PageId::FILE_HEADER, &page).await?;
        let store = Self {
            path: path.to_path_buf(),
            file,
            header,
            inner: Mutex::new(Inner::new(vec![Group::new(0)], MIN_GROWTH)),
            wal,
        };
        store.sync().await?;
        if let Some(dir) = path.parent() {
            fs.sync_dir(dir).await?;
        }
        Ok(store)
    }

    /// Opens an existing database file without a write-ahead log. The map is
    /// as of the last [`sync`](StorageBackend::sync).
    pub async fn open(fs: &F, path: &Path) -> Result<Self> {
        let (file, header, file_len) = Self::open_file(fs, path).await?;
        let mut page = PageBuf::zeroed();
        let mut groups = Vec::new();
        loop {
            let id = map_page(groups.len() as u64);
            read_raw(&file, id, &mut page).await?;
            page.verify(id, header.checksum)?;
            let group = Group::decode(&page).ok_or(StorageError::ReservedBitsSet(id))?;
            let full = group.high_water == GROUP_PAGES;
            groups.push(group);
            if !full {
                break;
            }
        }
        Ok(Self {
            path: path.to_path_buf(),
            file,
            header,
            inner: Mutex::new(Inner::new(groups, file_len)),
            wal: None,
        })
    }

    /// Opens an existing database file and brings its page map up to date
    /// from `recovered`, what [`Wal::open`] returned for the database's log.
    ///
    /// Each map page starts from the newer of its copy on disk and its
    /// latest full image in the log; a damaged copy on disk is replaced by
    /// the image. Then every logged allocate and free newer than that copy
    /// is applied in log order. Later map changes are logged in `wal`.
    pub async fn open_with_wal(
        fs: &F,
        path: &Path,
        wal: Rc<Wal<F>>,
        recovered: &Recovered,
    ) -> Result<Self> {
        let (file, header, file_len) = Self::open_file(fs, path).await?;
        let mut images: BTreeMap<u64, &[u8]> = BTreeMap::new();
        let mut last_group = 0;
        for r in &recovered.records {
            if r.kind == RecordKind::PAGE_IMAGE {
                if let Some(id) = body_page(&r.body) {
                    if is_reserved(id) && id != PageId::FILE_HEADER {
                        images.insert(group_of(id), &r.body[8..]);
                    }
                }
            } else if r.kind == RecordKind::PAGE_ALLOC {
                if let Some(id) = body_page(&r.body) {
                    last_group = last_group.max(group_of(id));
                }
            }
        }
        if let Some((&g, _)) = images.last_key_value() {
            last_group = last_group.max(g);
        }
        let mut groups = Vec::new();
        let mut page = PageBuf::zeroed();
        let mut g = 0u64;
        loop {
            let id = map_page(g);
            let on_disk = if offset(id)? + PAGE_SIZE as u64 <= file_len {
                read_raw(&file, id, &mut page).await?;
                if page.as_bytes().iter().all(|&b| b == 0) {
                    None
                } else {
                    match page.verify(id, header.checksum) {
                        Ok(_) => {
                            Some(Group::decode(&page).ok_or(StorageError::ReservedBitsSet(id))?)
                        }
                        // Torn while being written; the image repairs it.
                        Err(_) if images.contains_key(&g) => None,
                        Err(e) => return Err(e),
                    }
                }
            } else {
                None
            };
            let from_image = match images.get(&g) {
                Some(bytes) if bytes.len() == PAGE_SIZE => {
                    let mut img = PageBuf::zeroed();
                    img.as_bytes_mut().copy_from_slice(bytes);
                    img.verify(id, header.checksum)?;
                    Some(Group::decode(&img).ok_or(StorageError::ReservedBitsSet(id))?)
                }
                Some(_) => return Err(StorageError::ReservedBitsSet(id)),
                None => None,
            };
            let group = match (on_disk, from_image) {
                (Some(d), Some(i)) => Some(if i.lsn > d.lsn { i } else { d }),
                (d, i) => d.or(i),
            };
            match group {
                Some(group) => groups.push(group),
                None if g <= last_group || g == 0 => groups.push(Group::new(g)),
                None => break,
            }
            if g >= last_group && groups[g as usize].high_water < GROUP_PAGES {
                break;
            }
            g += 1;
        }
        let mut inner = Inner::new(groups, file_len);
        for r in &recovered.records {
            let state = match r.kind {
                RecordKind::PAGE_ALLOC => PageState::Allocated,
                RecordKind::PAGE_FREE => PageState::Free,
                _ => continue,
            };
            let Some(id) = body_page(&r.body) else {
                continue;
            };
            let gi = group_of(id);
            while inner.groups.len() as u64 <= gi {
                let n = inner.groups.len() as u64;
                inner.groups.push(Group::new(n));
            }
            let group = &mut inner.groups[gi as usize];
            if r.lsn <= group.lsn {
                continue;
            }
            let index = id.0 % GROUP_PAGES;
            if state == PageState::Allocated && group.get(index) == PageState::Written {
                // Allocated before the map copy, already written since.
            } else {
                group.set(index, state);
            }
            group.high_water = group.high_water.max(index + 1);
            group.lsn = r.lsn;
            group.hint = 0;
        }
        for group in &mut inner.groups {
            group.dirty = true;
            group.hint = 0;
        }
        Ok(Self {
            path: path.to_path_buf(),
            file,
            header,
            inner: Mutex::new(inner),
            wal: Some(wal),
        })
    }

    async fn open_file(fs: &F, path: &Path) -> Result<(F::File, FileHeader, u64)> {
        let file = fs.open(path, opts(false)).await?;
        let file_len = file.size().await?;
        let mut page = PageBuf::zeroed();
        read_raw(&file, PageId::FILE_HEADER, &mut page).await?;
        let header = FileHeader::decode(&page)?;
        header.features.check_open(true)?;
        Ok((file, header, file_len))
    }

    /// What the page map records for `id`.
    pub fn page_state(&self, id: PageId) -> Result<PageState> {
        lock(&self.inner).state(id)
    }

    /// Logs a map change for `id` and records its LSN in the page's group.
    fn log(&self, inner: &mut Inner, kind: RecordKind, id: PageId) -> Result<()> {
        if let Some(wal) = &self.wal {
            let lsn = wal
                .append(kind, 0, Lsn::ZERO, &page_body(id))
                .map_err(wal_err)?;
            inner.groups[group_of(id) as usize].lsn = lsn;
        }
        Ok(())
    }

    /// The decoded file header.
    pub fn header(&self) -> &FileHeader {
        &self.header
    }

    fn checksum(&self) -> ChecksumAlgorithm {
        self.header.checksum
    }

    /// Shortens the file to the pages below the high-water mark, giving
    /// back the room that growing in steps reserved ahead. No page above the
    /// mark has ever been written, so nothing is lost; a crash during the
    /// trim leaves the file at either length, and both open. Compaction
    /// calls it on the finished copy.
    pub async fn trim(&self) -> Result<()> {
        let change = self
            .length_change(|inner| {
                let len = inner.page_count() * PAGE_SIZE as u64;
                (len < inner.file_len).then_some(len)
            })
            .await;
        let Some((len, _resizing)) = change else {
            return Ok(());
        };
        self.file.set_len(len).await?;
        self.file.sync_data().await?;
        lock(&self.inner).file_len = len;
        Ok(())
    }

    /// Waits until no other task is changing the file's length, then asks
    /// `target` for the new length (`None`: leave it as it is). The change
    /// is the caller's until the returned guard drops. Only one change is
    /// in flight at a time: two could land in either order, and a shorter
    /// one landing last would cut off pages written past it.
    async fn length_change(
        &self,
        target: impl Fn(&Inner) -> Option<u64>,
    ) -> Option<(u64, Resizing<'_>)> {
        std::future::poll_fn(|cx| {
            let mut inner = lock(&self.inner);
            let Some(len) = target(&inner) else {
                return Poll::Ready(None);
            };
            if inner.resizing {
                inner.resize_waiters.push(cx.waker().clone());
                return Poll::Pending;
            }
            inner.resizing = true;
            Poll::Ready(Some((len, Resizing(&self.inner))))
        })
        .await
    }

    /// Grows the file so that page `id` lies inside it.
    async fn ensure_len(&self, id: PageId) -> Result<()> {
        let needed = offset(id)? + PAGE_SIZE as u64;
        if needed <= lock(&self.inner).file_len {
            return Ok(());
        }
        let change = self
            .length_change(|inner| {
                let current = inner.file_len;
                (needed > current).then(|| {
                    let step = (current / 8).clamp(MIN_GROWTH, MAX_GROWTH);
                    needed
                        .max(current + step)
                        .next_multiple_of(PAGE_SIZE as u64)
                })
            })
            .await;
        let Some((new_len, _resizing)) = change else {
            return Ok(());
        };
        self.file.set_len(new_len).await?;
        lock(&self.inner).file_len = new_len;
        Ok(())
    }

    /// Checks that `id` may be read or written through the trait.
    fn check_access(&self, id: PageId) -> Result<PageState> {
        let state = lock(&self.inner).state(id)?;
        match state {
            PageState::Reserved => Err(StorageError::ReservedPage(id)),
            PageState::Free => Err(StorageError::PageNotAllocated(id)),
            s => Ok(s),
        }
    }
}

impl<F: Fs> StorageBackend for PageStore<F> {
    async fn read_page(&self, id: PageId, buf: &mut PageBuf) -> Result<PageHeader> {
        if self.check_access(id)? == PageState::Allocated {
            return Err(StorageError::PageNotWritten(id));
        }
        let off = offset(id)?;
        if off + PAGE_SIZE as u64 > lock(&self.inner).file_len {
            // The file was extended for this page, but a crash undid the
            // extension. The page reads as zeros, which fail the checksum
            // like any other lost write.
            buf.as_bytes_mut().fill(0);
        } else {
            read_raw(&self.file, id, buf).await?;
        }
        buf.verify(id, self.checksum())
    }

    async fn write_page(&self, id: PageId, buf: &mut PageBuf) -> Result<()> {
        self.check_access(id)?;
        buf.seal(id, self.checksum());
        self.ensure_len(id).await?;
        write_raw(&self.file, id, buf).await?;
        // The page may have been freed while the write was in flight; only
        // a page that is still allocated becomes written.
        let mut inner = lock(&self.inner);
        if inner.state(id)? != PageState::Free {
            inner.set_state(id, PageState::Written);
        }
        Ok(())
    }

    fn max_pages_per_write(&self) -> usize {
        MAX_PAGES_PER_WRITE
    }

    async fn write_pages(&self, first: PageId, bufs: &mut [PageBuf]) -> Result<()> {
        self.write_runs(&mut [(first, bufs)]).await
    }

    fn max_runs_per_write(&self) -> usize {
        MAX_RUNS_PER_WRITE
    }

    async fn write_runs(&self, runs: &mut [(PageId, &mut [PageBuf])]) -> Result<()> {
        let mut last = PageId::FILE_HEADER;
        for (first, bufs) in runs.iter_mut() {
            for (n, buf) in (0..).zip(bufs.iter_mut()) {
                let id = PageId(first.0.saturating_add(n));
                self.check_access(id)?;
                buf.seal(id, self.checksum());
                last = last.max(id);
            }
        }
        if last == PageId::FILE_HEADER {
            return Ok(());
        }
        self.ensure_len(last).await?;
        let mut ios = Vec::with_capacity(runs.len());
        for (first, bufs) in runs.iter() {
            let mut io = IoBuf::with_len(bufs.len() * PAGE_SIZE);
            for (to, buf) in io
                .as_mut_slice()
                .as_chunks_mut::<PAGE_SIZE>()
                .0
                .iter_mut()
                .zip(bufs.iter())
            {
                to.copy_from_slice(buf.as_bytes());
            }
            ios.push((io, offset(*first)?));
        }
        self.file.write_each(ios).await?;
        // As for one page: only pages still allocated become written.
        let mut inner = lock(&self.inner);
        for (first, bufs) in runs.iter() {
            for id in (first.0..).take(bufs.len()) {
                let id = PageId(id);
                if inner.state(id)? != PageState::Free {
                    inner.set_state(id, PageState::Written);
                }
            }
        }
        Ok(())
    }

    async fn allocate_page(&self) -> Result<PageId> {
        let mut inner = lock(&self.inner);
        let id = inner.allocate();
        if let Err(e) = self.log(&mut inner, RecordKind::PAGE_ALLOC, id) {
            inner.set_state(id, PageState::Free);
            return Err(e);
        }
        Ok(id)
    }

    async fn free_page(&self, id: PageId) -> Result<()> {
        let mut inner = lock(&self.inner);
        match inner.state(id)? {
            PageState::Reserved => return Err(StorageError::ReservedPage(id)),
            PageState::Free => return Err(StorageError::PageNotAllocated(id)),
            _ => {}
        }
        self.log(&mut inner, RecordKind::PAGE_FREE, id)?;
        inner.set_state(id, PageState::Free);
        Ok(())
    }

    async fn sync(&self) -> Result<()> {
        // Encode the changed map pages. With a log, each is logged as a full
        // image first, under the same lock, so no allocate or free can slip
        // between the copy and its image. A torn map write is then repaired
        // from the image by recovery.
        let (dirty, logged) = {
            let mut inner = lock(&self.inner);
            let mut dirty: Vec<(PageId, PageBuf)> = Vec::new();
            let mut logged: Option<Lsn> = None;
            for (n, g) in inner.groups.iter_mut().enumerate() {
                if !g.dirty {
                    continue;
                }
                let id = map_page(n as u64);
                let mut page = PageBuf::zeroed();
                g.encode(&mut page);
                page.seal(id, self.checksum());
                if let Some(wal) = &self.wal {
                    let mut body = page_body(id).to_vec();
                    body.extend_from_slice(page.as_bytes());
                    let lsn = wal
                        .append(RecordKind::PAGE_IMAGE, 0, Lsn::ZERO, &body)
                        .map_err(wal_err)?;
                    logged = Some(lsn);
                }
                g.dirty = false;
                dirty.push((id, page));
            }
            (dirty, logged)
        };
        let result = async {
            if let (Some(wal), Some(lsn)) = (&self.wal, logged) {
                // Write-ahead: the images and every logged change they
                // contain are durable before a map page is overwritten.
                wal.flush(Lsn(lsn.0 + 1)).await.map_err(wal_err)?;
            }
            for (id, page) in &dirty {
                self.ensure_len(*id).await?;
                write_raw(&self.file, *id, page).await?;
            }
            self.file.sync_data().await?;
            Ok(())
        }
        .await;
        if result.is_err() {
            // Write the maps again on the next sync.
            let mut inner = lock(&self.inner);
            for (id, _) in &dirty {
                inner.groups[group_of(*id) as usize].dirty = true;
            }
        }
        result
    }

    fn page_count(&self) -> u64 {
        lock(&self.inner).page_count()
    }
}
