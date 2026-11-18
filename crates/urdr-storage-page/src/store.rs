//! [`PageStore`]: the on-disk [`StorageBackend`].

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use urdr_io::{DirectIo, File, Fs, IoBuf, OpenOptions};
use urdr_storage_api::{
    ChecksumAlgorithm, FileHeader, PAGE_SIZE, PageBuf, PageHeader, PageId, Result, StorageBackend,
    StorageError,
};

use crate::map::{GROUP_PAGES, Group, PageState, group_of, map_page};

/// The file grows by at least this much at a time.
const MIN_GROWTH: u64 = 1024 * 1024;
/// And by at most this much beyond what is needed.
const MAX_GROWTH: u64 = 64 * 1024 * 1024;

#[derive(Debug)]
struct Inner {
    groups: Vec<Group>,
    /// Current length of the data file in bytes.
    file_len: u64,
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
/// The map is written by [`sync`](StorageBackend::sync). Crash safety of the
/// map (replaying allocations from the write-ahead log) is part 2 of P0-17.
pub struct PageStore<F: Fs> {
    path: PathBuf,
    file: F::File,
    header: FileHeader,
    inner: Mutex<Inner>,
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

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    // Every update completes before any point that could panic.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl<F: Fs> PageStore<F> {
    /// Creates a new database file at `path`, which must not exist yet, and
    /// makes it durable.
    pub async fn create(fs: &F, path: &Path, database_id: [u8; 16]) -> Result<Self> {
        let file = fs.open(path, opts(true)).await?;
        if file.size().await? != 0 {
            return Err(StorageError::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} already holds data", path.display()),
            )));
        }
        let header = FileHeader::new(database_id);
        let mut page = PageBuf::zeroed();
        header.encode_into(&mut page);
        file.set_len(MIN_GROWTH).await?;
        write_raw(&file, PageId::FILE_HEADER, &page).await?;
        let store = Self {
            path: path.to_path_buf(),
            file,
            header,
            inner: Mutex::new(Inner {
                groups: vec![Group::new(0)],
                file_len: MIN_GROWTH,
            }),
        };
        store.sync().await?;
        if let Some(dir) = path.parent() {
            fs.sync_dir(dir).await?;
        }
        Ok(store)
    }

    /// Opens an existing database file.
    pub async fn open(fs: &F, path: &Path) -> Result<Self> {
        let file = fs.open(path, opts(false)).await?;
        let file_len = file.size().await?;
        let mut page = PageBuf::zeroed();
        read_raw(&file, PageId::FILE_HEADER, &mut page).await?;
        let header = FileHeader::decode(&page)?;
        header.features.check_open(true)?;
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
            inner: Mutex::new(Inner { groups, file_len }),
        })
    }

    /// The decoded file header.
    pub fn header(&self) -> &FileHeader {
        &self.header
    }

    fn checksum(&self) -> ChecksumAlgorithm {
        self.header.checksum
    }

    /// Grows the file so that page `id` lies inside it.
    async fn ensure_len(&self, id: PageId) -> Result<()> {
        let needed = offset(id)? + PAGE_SIZE as u64;
        let current = lock(&self.inner).file_len;
        if needed <= current {
            return Ok(());
        }
        let step = (current / 8).clamp(MIN_GROWTH, MAX_GROWTH);
        let new_len = needed
            .max(current + step)
            .next_multiple_of(PAGE_SIZE as u64);
        self.file.set_len(new_len).await?;
        let mut inner = lock(&self.inner);
        inner.file_len = inner.file_len.max(new_len);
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
        read_raw(&self.file, id, buf).await?;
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

    async fn allocate_page(&self) -> Result<PageId> {
        Ok(lock(&self.inner).allocate())
    }

    async fn free_page(&self, id: PageId) -> Result<()> {
        self.check_access(id)?;
        lock(&self.inner).set_state(id, PageState::Free);
        Ok(())
    }

    async fn sync(&self) -> Result<()> {
        let mut dirty: Vec<(PageId, PageBuf)> = {
            let mut inner = lock(&self.inner);
            inner
                .groups
                .iter_mut()
                .enumerate()
                .filter(|(_, g)| g.dirty)
                .map(|(n, g)| {
                    g.dirty = false;
                    let mut page = PageBuf::zeroed();
                    g.encode(&mut page);
                    (map_page(n as u64), page)
                })
                .collect()
        };
        let result = async {
            for (id, page) in &mut dirty {
                page.seal(*id, self.checksum());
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
