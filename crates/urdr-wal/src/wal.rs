//! The log writer, group commit, control file and recovery.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};

use urdr_io::{DirectIo, File, Fs, IO_ALIGN, IoBuf, OpenOptions};
use urdr_storage_api::{ChecksumAlgorithm, Lsn};

use crate::format::{
    Frame, RECORD_ALIGN, RECORD_HEADER_SIZE, Record, RecordKind, SEGMENT_HEADER_SIZE,
    SegmentHeader, decode_frame, decode_record, segment_name,
};
use crate::{Result, WalError};

const CONTROL_FILE: &str = "wal.ctl";
const CONTROL_TMP: &str = "wal.ctl.tmp";
const CONTROL_MAGIC: [u8; 8] = *b"URDRCTL\n";
const ALIGN: u64 = IO_ALIGN as u64;

/// Log settings fixed when the log is created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalConfig {
    /// Size of each segment file in bytes: a multiple of 4096, at least
    /// 64 KiB. The default is 16 MiB.
    pub segment_size: u64,
}

impl Default for WalConfig {
    fn default() -> Self {
        Self {
            segment_size: 16 * 1024 * 1024,
        }
    }
}

impl WalConfig {
    fn check(&self) -> Result<()> {
        if self.segment_size % ALIGN != 0 || self.segment_size < 64 * 1024 {
            return Err(WalError::InvalidConfig(format!(
                "segment size {} must be a multiple of 4096 and at least 64 KiB",
                self.segment_size
            )));
        }
        Ok(())
    }

    /// The largest record body a segment can hold.
    pub fn max_body(&self) -> usize {
        (self.segment_size - SEGMENT_HEADER_SIZE) as usize - RECORD_HEADER_SIZE * 2
    }
}

/// Why a log takes no more records until it is opened again
/// ([`Wal::failure`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The disk had no room for a write. Everything it took before is
    /// sound, so the log can be opened again once there is room.
    DiskFull,
    /// Any other error, a user's quota being used up among them, and every
    /// failed sync. What reached the disk is not known.
    Disk(io::ErrorKind),
}

/// Pending bytes for one segment, starting at a block-aligned offset.
#[derive(Debug)]
struct Chunk {
    segment: u64,
    base: u64,
    data: Vec<u8>,
}

#[derive(Debug)]
struct State {
    epoch: u32,
    next_lsn: u64,
    durable: u64,
    chunks: VecDeque<Chunk>,
    flushing: bool,
    /// Why a flush failed; the log then takes nothing more (it is
    /// poisoned).
    failure: Option<Failure>,
    flush_gen: u64,
    waiters: Vec<Waker>,
    first_segment: u64,
}

/// What recovery found in the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovered {
    /// Where redo must start: the redo LSN of the last checkpoint, or the
    /// start of the log.
    pub redo_start: Lsn,
    /// The end of the valid log; new records are appended here.
    pub end: Lsn,
    /// Every valid record from `redo_start` to `end`, in order.
    pub records: Vec<Record>,
}

impl Recovered {
    /// Transactions with a commit record among the recovered records.
    /// Transactions without one are treated as aborted.
    pub fn committed(&self) -> std::collections::BTreeSet<u64> {
        self.records
            .iter()
            .filter(|r| r.kind == RecordKind::COMMIT)
            .map(|r| r.txn)
            .collect()
    }
}

/// A write-ahead log for one database.
///
/// [`append`](Self::append) adds a record to an in-memory buffer and returns
/// its LSN at once. [`flush`](Self::flush) makes everything up to an LSN
/// durable; concurrent flushes share one write and one `sync_data` (group
/// commit). A failed flush poisons the log: every later call fails until it
/// is reopened, which recovers from what reached the disk.
pub struct Wal<F: Fs> {
    fs: F,
    dir: PathBuf,
    config: WalConfig,
    database_id: [u8; 16],
    state: Mutex<State>,
    files: Mutex<BTreeMap<u64, Arc<F::File>>>,
}

impl<F: Fs> std::fmt::Debug for Wal<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wal")
            .field("dir", &self.dir)
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

fn opts(create: bool) -> OpenOptions {
    OpenOptions {
        create,
        direct: DirectIo::Prefer,
    }
}

async fn write_all<Fl: File>(file: &Fl, data: &[u8], offset: u64) -> Result<()> {
    let mut buf = IoBuf::with_len(data.len());
    buf.as_mut_slice()[..data.len()].copy_from_slice(data);
    let (_, r) = file.write_at(buf, offset).await;
    Ok(r?)
}

async fn remove_if_there<F: Fs>(fs: &F, path: &Path) -> Result<()> {
    match fs.remove(path).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

async fn read_all<Fl: File>(file: &Fl, len: u64, offset: u64) -> Result<Vec<u8>> {
    let (buf, r) = file.read_at(IoBuf::with_len(len as usize), offset).await;
    r?;
    Ok(buf.as_slice()[..len as usize].to_vec())
}

fn encode_control(database_id: &[u8; 16], segment_size: u64, first_segment: u64) -> Vec<u8> {
    let mut b = vec![0u8; IO_ALIGN];
    b[0..8].copy_from_slice(&CONTROL_MAGIC);
    b[8..10].copy_from_slice(&crate::format::WAL_FORMAT_VERSION.to_le_bytes());
    b[16..32].copy_from_slice(database_id);
    b[32..40].copy_from_slice(&segment_size.to_le_bytes());
    b[40..48].copy_from_slice(&first_segment.to_le_bytes());
    let crc = ChecksumAlgorithm::Crc32c.checksum(&b[0..60]);
    b[60..64].copy_from_slice(&crc.to_le_bytes());
    b
}

fn decode_control(b: &[u8]) -> Result<([u8; 16], u64, u64)> {
    let bad = |reason: &str| WalError::BadSegment {
        name: CONTROL_FILE.into(),
        reason: reason.into(),
    };
    if b.len() < 64 || b[0..8] != CONTROL_MAGIC {
        return Err(bad("bad magic"));
    }
    let crc = u32::from_le_bytes([b[60], b[61], b[62], b[63]]);
    if ChecksumAlgorithm::Crc32c.checksum(&b[0..60]) != crc {
        return Err(bad("checksum mismatch"));
    }
    let version = u16::from_le_bytes([b[8], b[9]]);
    if version != crate::format::WAL_FORMAT_VERSION {
        return Err(bad(&format!("unsupported version {version}")));
    }
    let mut id = [0u8; 16];
    id.copy_from_slice(&b[16..32]);
    let mut s = [0u8; 8];
    s.copy_from_slice(&b[32..40]);
    let mut f = [0u8; 8];
    f.copy_from_slice(&b[40..48]);
    Ok((id, u64::from_le_bytes(s), u64::from_le_bytes(f)))
}

/// Waits until the flush generation moves past `gen`.
struct FlushChanged<'a> {
    state: &'a Mutex<State>,
    seen_gen: u64,
}

impl Future for FlushChanged<'_> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut s = lock(self.state);
        if s.flush_gen != self.seen_gen {
            return Poll::Ready(());
        }
        s.waiters.push(cx.waker().clone());
        Poll::Pending
    }
}

fn lock(m: &Mutex<State>) -> MutexGuard<'_, State> {
    // State updates are completed before any point that could panic, so a
    // poisoned lock still holds consistent data.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl<F: Fs> Wal<F> {
    /// Creates a new, empty log in `dir`, which must exist and hold no log.
    pub async fn create(
        fs: F,
        dir: &Path,
        database_id: [u8; 16],
        config: WalConfig,
    ) -> Result<Self> {
        config.check()?;
        let wal = Self::new_unopened(fs, dir, database_id, config, 0, 1, SEGMENT_HEADER_SIZE);
        wal.write_control(0).await?;
        wal.segment_file(0).await?;
        Ok(wal)
    }

    /// Opens the log in `dir`, recovers it and returns what recovery found.
    ///
    /// A torn tail (records that were never made durable) is discarded. A
    /// damaged record followed by records written after it was durable is
    /// [`WalError::MidLogCorruption`], and so is a segment that cannot be
    /// read although it, or a later one, holds records. The end of what was
    /// recovered is written and synced again, as a read can return what
    /// never reached the disk.
    pub async fn open(fs: F, dir: &Path, database_id: [u8; 16]) -> Result<(Self, Recovered)> {
        let ctl_file = fs.open(&dir.join(CONTROL_FILE), opts(false)).await?;
        let ctl = read_all(&ctl_file, ALIGN, 0).await?;
        drop(ctl_file);
        let (id, segment_size, first_segment) = decode_control(&ctl)?;
        if id != database_id {
            return Err(WalError::WrongDatabase);
        }
        let config = WalConfig { segment_size };
        config.check()?;
        let wal = Self::new_unopened(fs, dir, database_id, config, first_segment, 0, 0);
        let recovered = wal.recover(first_segment).await?;
        Ok((wal, recovered))
    }

    /// The names of the log's files in `dir`: the control file and every
    /// segment from the first one the control file names to the last that
    /// exists. Empty when `dir` has no control file. Segments before the
    /// first (left behind by a crash while the log was being truncated)
    /// are not included.
    ///
    /// A database that replaces its files (`urdr-txn` compaction) uses this
    /// to know which files belong to the log.
    pub async fn file_names(fs: &F, dir: &Path) -> Result<Vec<String>> {
        let ctl_file = match fs.open(&dir.join(CONTROL_FILE), opts(false)).await {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let ctl = read_all(&ctl_file, ALIGN, 0).await?;
        drop(ctl_file);
        let (_, _, first_segment) = decode_control(&ctl)?;
        let mut names = vec![CONTROL_FILE.to_owned()];
        let mut index = first_segment;
        loop {
            let name = segment_name(index);
            match fs.open(&dir.join(&name), opts(false)).await {
                Ok(_) => names.push(name),
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) => return Err(e.into()),
            }
            index += 1;
        }
        Ok(names)
    }

    /// Deletes the log in `dir`: every segment up to the last that exists
    /// (newest first, including any left before the first segment by a
    /// crash during truncation), then the control file. Interrupted, it can
    /// run again: the control file goes last, and segments are found again
    /// from it.
    ///
    /// A database that replaces its files (`urdr-txn` compaction) uses this,
    /// so that no old segment is left to be read as part of a new log.
    pub async fn remove_files(fs: &F, dir: &Path) -> Result<()> {
        let names = Self::file_names(fs, dir).await?;
        let Some(last) = names
            .last()
            .and_then(|n| crate::format::parse_segment_name(n))
        else {
            return remove_if_there(fs, &dir.join(CONTROL_FILE)).await;
        };
        for index in (0..=last).rev() {
            remove_if_there(fs, &dir.join(segment_name(index))).await?;
        }
        fs.sync_dir(dir).await?;
        remove_if_there(fs, &dir.join(CONTROL_FILE)).await?;
        fs.sync_dir(dir).await?;
        Ok(())
    }

    fn new_unopened(
        fs: F,
        dir: &Path,
        database_id: [u8; 16],
        config: WalConfig,
        first_segment: u64,
        epoch: u32,
        start: u64,
    ) -> Self {
        let start = first_segment * config.segment_size + start;
        Self {
            fs,
            dir: dir.to_path_buf(),
            config,
            database_id,
            state: Mutex::new(State {
                epoch,
                next_lsn: start,
                durable: start,
                chunks: VecDeque::new(),
                flushing: false,
                failure: None,
                flush_gen: 0,
                waiters: Vec::new(),
                first_segment,
            }),
            files: Mutex::new(BTreeMap::new()),
        }
    }

    /// The highest LSN known to be durable.
    pub fn durable_lsn(&self) -> Lsn {
        Lsn(lock(&self.state).durable)
    }

    /// The LSN the next record will get (the end of the appended log).
    pub fn end_lsn(&self) -> Lsn {
        Lsn(lock(&self.state).next_lsn)
    }

    /// Why the log refuses every call since a flush failed
    /// ([`WalError::Poisoned`]), or `None` while it works.
    pub fn failure(&self) -> Option<Failure> {
        lock(&self.state).failure
    }

    /// The log's settings.
    pub fn config(&self) -> WalConfig {
        self.config
    }

    /// Appends a record to the in-memory buffer and returns its LSN. The
    /// record is durable only after a [`flush`](Self::flush) covering it.
    pub fn append(&self, kind: RecordKind, txn: u64, prev_lsn: Lsn, body: &[u8]) -> Result<Lsn> {
        // The body is scanned for runs of zeros once, here; the frame is
        // sized and encoded from that.
        let mut rec = Frame::new(kind, body);
        let size = rec.size();
        let max = self.config.max_body();
        if body.len() > max {
            return Err(WalError::RecordTooLarge { size, max });
        }
        let seg_size = self.config.segment_size;
        let mut s = lock(&self.state);
        if s.failure.is_some() {
            return Err(WalError::Poisoned);
        }
        let mut segment = s.next_lsn / seg_size;
        let mut off = s.next_lsn % seg_size;
        if off < SEGMENT_HEADER_SIZE {
            // The previous record ended exactly at a segment boundary.
            s.next_lsn = segment * seg_size + SEGMENT_HEADER_SIZE;
            off = SEGMENT_HEADER_SIZE;
        }
        if off + size as u64 > seg_size {
            // Close this segment and continue in the next one.
            if seg_size - off >= RECORD_HEADER_SIZE as u64 {
                let mut end = Frame::new(RecordKind::SEGMENT_END, &[]);
                end.lsn = Lsn(s.next_lsn);
                end.epoch = s.epoch;
                end.durable_before = Lsn(s.durable);
                Self::push_record(&mut s, segment, off, &end);
            }
            segment += 1;
            s.next_lsn = segment * seg_size + SEGMENT_HEADER_SIZE;
        }
        let lsn = s.next_lsn;
        rec.lsn = Lsn(lsn);
        rec.epoch = s.epoch;
        rec.txn = txn;
        rec.prev_lsn = prev_lsn;
        rec.durable_before = Lsn(s.durable);
        Self::push_record(&mut s, segment, lsn % seg_size, &rec);
        s.next_lsn = lsn + size as u64;
        Ok(Lsn(lsn))
    }

    fn push_record(s: &mut State, segment: u64, off: u64, rec: &Frame<'_>) {
        let needs_chunk = s.chunks.back().is_none_or(|c| c.segment != segment);
        if needs_chunk {
            let base = off - off % ALIGN;
            s.chunks.push_back(Chunk {
                segment,
                base,
                data: Vec::new(),
            });
        }
        if let Some(c) = s.chunks.back_mut() {
            let at = (off - c.base) as usize;
            c.data.resize(at, 0);
            rec.encode(&mut c.data);
        }
    }

    /// Appends a commit record for `txn` and makes it durable.
    pub async fn commit(&self, txn: u64, prev_lsn: Lsn) -> Result<Lsn> {
        let lsn = self.append(RecordKind::COMMIT, txn, prev_lsn, &[])?;
        self.flush(Lsn(lsn.0 + 1)).await?;
        Ok(lsn)
    }

    /// Appends a checkpoint record naming `redo_start` and makes it durable.
    pub async fn checkpoint(&self, redo_start: Lsn) -> Result<Lsn> {
        let lsn = self.append(
            RecordKind::CHECKPOINT,
            0,
            Lsn::ZERO,
            &redo_start.0.to_le_bytes(),
        )?;
        self.flush(Lsn(lsn.0 + 1)).await?;
        Ok(lsn)
    }

    /// Makes every record that starts before `upto` durable. Concurrent
    /// callers share one write and one flush.
    pub async fn flush(&self, upto: Lsn) -> Result<()> {
        loop {
            let step = {
                let mut s = lock(&self.state);
                if s.failure.is_some() {
                    return Err(WalError::Poisoned);
                }
                if s.durable >= upto.0 || s.durable >= s.next_lsn {
                    return Ok(());
                }
                if s.flushing {
                    Err(s.flush_gen)
                } else {
                    s.flushing = true;
                    let chunks: Vec<(u64, u64, Vec<u8>)> = s
                        .chunks
                        .iter()
                        .map(|c| (c.segment, c.base, c.data.clone()))
                        .collect();
                    Ok((s.next_lsn, chunks))
                }
            };
            let (end, chunks) = match step {
                Ok(work) => work,
                Err(seen_gen) => {
                    // Another caller is flushing: wait for it, then check
                    // whether it covered our records.
                    FlushChanged {
                        state: &self.state,
                        seen_gen,
                    }
                    .await;
                    continue;
                }
            };
            let result = self.write_chunks(&chunks).await;
            let waiters = {
                let mut s = lock(&self.state);
                s.flushing = false;
                s.flush_gen += 1;
                match &result {
                    Ok(()) => {
                        s.durable = end;
                        Self::trim(&mut s, end, self.config.segment_size);
                    }
                    Err(e) => {
                        // A failed sync has said so already.
                        s.failure.get_or_insert(match e {
                            WalError::Io(e) if e.kind() == io::ErrorKind::StorageFull => {
                                Failure::DiskFull
                            }
                            WalError::Io(e) => Failure::Disk(e.kind()),
                            _ => Failure::Disk(io::ErrorKind::Other),
                        });
                    }
                }
                std::mem::take(&mut s.waiters)
            };
            for w in waiters {
                w.wake();
            }
            result?;
        }
    }

    /// Makes everything appended so far durable.
    pub async fn flush_all(&self) -> Result<()> {
        let end = self.end_lsn();
        self.flush(end).await
    }

    fn trim(s: &mut State, end: u64, seg_size: u64) {
        let end_seg = end / seg_size;
        let end_off = end % seg_size;
        while s.chunks.front().is_some_and(|c| c.segment < end_seg) {
            s.chunks.pop_front();
        }
        if let Some(c) = s.chunks.front_mut() {
            if c.segment == end_seg {
                let keep_from = end_off - end_off % ALIGN;
                if keep_from > c.base {
                    let cut = ((keep_from - c.base) as usize).min(c.data.len());
                    c.data.drain(..cut);
                    c.base = keep_from;
                }
            }
        }
    }

    async fn write_chunks(&self, chunks: &[(u64, u64, Vec<u8>)]) -> Result<()> {
        for (segment, base, data) in chunks {
            if data.is_empty() {
                continue;
            }
            let file = self.segment_file(*segment).await?;
            write_all(&*file, data, *base).await?;
            self.synced(file.sync_data().await)?;
        }
        Ok(())
    }

    /// Passes on the result of a sync, and remembers a failed one as
    /// [`Failure::Disk`] whatever its error: the system may have dropped
    /// writes it had accepted.
    fn synced(&self, result: io::Result<()>) -> Result<()> {
        if let Err(e) = &result {
            lock(&self.state).failure = Some(Failure::Disk(e.kind()));
        }
        Ok(result?)
    }

    /// Opens segment `index` for writing, creating and preallocating it if
    /// needed, and makes its header and directory entry durable.
    async fn segment_file(&self, index: u64) -> Result<Arc<F::File>> {
        if let Some(f) = self.files_lock().get(&index) {
            return Ok(Arc::clone(f));
        }
        let path = self.dir.join(segment_name(index));
        let file = self.fs.open(&path, opts(true)).await?;
        if file.size().await? >= self.config.segment_size {
            let block = read_all(&file, ALIGN, 0).await?;
            if let Ok(h) = SegmentHeader::decode(&block, &segment_name(index)) {
                if h.database_id != self.database_id {
                    return Err(WalError::WrongDatabase);
                }
                if h.index != index || h.segment_size != self.config.segment_size {
                    return Err(WalError::BadSegment {
                        name: segment_name(index),
                        reason: "header does not match its position".into(),
                    });
                }
            }
        } else {
            file.set_len(self.config.segment_size).await?;
        }
        // Write and sync the header even when the file already has a valid
        // one: what reads return may be cached data that never became
        // durable (a crash during creation, or a failed sync whose writes
        // were dropped). Rewriting identical bytes is harmless.
        let mut block = vec![0u8; IO_ALIGN];
        SegmentHeader {
            database_id: self.database_id,
            segment_size: self.config.segment_size,
            index,
        }
        .encode(&mut block);
        write_all(&file, &block, 0).await?;
        self.synced(file.sync_data().await)?;
        self.synced(self.fs.sync_dir(&self.dir).await)?;
        let file = Arc::new(file);
        self.files_lock().insert(index, Arc::clone(&file));
        Ok(file)
    }

    fn files_lock(&self) -> MutexGuard<'_, BTreeMap<u64, Arc<F::File>>> {
        self.files.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn write_control(&self, first_segment: u64) -> Result<()> {
        let tmp = self.dir.join(CONTROL_TMP);
        let f = self.fs.open(&tmp, opts(true)).await?;
        let block = encode_control(&self.database_id, self.config.segment_size, first_segment);
        write_all(&f, &block, 0).await?;
        f.sync_data().await?;
        drop(f);
        self.fs.rename(&tmp, &self.dir.join(CONTROL_FILE)).await?;
        self.fs.sync_dir(&self.dir).await?;
        Ok(())
    }

    /// Removes segments that hold only records before `lsn`. Call after a
    /// checkpoint whose redo start is `lsn`.
    pub async fn truncate_before(&self, lsn: Lsn) -> Result<()> {
        let keep = lsn.0 / self.config.segment_size;
        let first = lock(&self.state).first_segment;
        if keep <= first {
            return Ok(());
        }
        // Record the new start first: a crash between the two steps leaves
        // unreferenced old segments, never a reference to a missing one.
        self.write_control(keep).await?;
        lock(&self.state).first_segment = keep;
        for index in first..keep {
            self.files_lock().remove(&index);
            match self.fs.remove(&self.dir.join(segment_name(index))).await {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        self.fs.sync_dir(&self.dir).await?;
        Ok(())
    }

    /// The bytes of segment `index` as they are, valid or not and up to the
    /// segment size, or `None` if the file does not exist.
    async fn segment_bytes(&self, index: u64) -> Result<Option<Vec<u8>>> {
        let path = self.dir.join(segment_name(index));
        let file = match self.fs.open(&path, opts(false)).await {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let size = file.size().await?.min(self.config.segment_size);
        Ok(Some(read_all(&file, size - size % ALIGN, 0).await?))
    }

    /// Reads a whole segment, or `None` if it does not exist or its header
    /// is not a valid header for this log: an unfinished creation, or
    /// damage ([`check_unreadable`](Self::check_unreadable) tells which).
    async fn read_segment(&self, index: u64) -> Result<Option<Vec<u8>>> {
        let Some(bytes) = self.segment_bytes(index).await? else {
            return Ok(None);
        };
        if (bytes.len() as u64) < self.config.segment_size {
            return Ok(None);
        }
        let header = match SegmentHeader::decode(&bytes[..IO_ALIGN], &segment_name(index)) {
            Ok(h) => h,
            Err(_) => return Ok(None),
        };
        if header.database_id != self.database_id {
            return Err(WalError::WrongDatabase);
        }
        if header.index != index || header.segment_size != self.config.segment_size {
            return Err(WalError::BadSegment {
                name: segment_name(index),
                reason: "header does not match its position".into(),
            });
        }
        Ok(Some(bytes))
    }

    async fn recover(&self, first_segment: u64) -> Result<Recovered> {
        let seg_size = self.config.segment_size;
        let mut records: Vec<Record> = Vec::new();
        let mut epoch = 0u32;
        let mut index = first_segment;
        let mut end = index * seg_size + SEGMENT_HEADER_SIZE;
        let mut tail: Vec<u8> = Vec::new();
        // The last segment that holds records: its index, where they end in
        // it, and its bytes. Everything before `proven` was durable when
        // the last record was written.
        let mut last: Option<(u64, u64, Vec<u8>)> = None;
        let mut proven = 0u64;
        'segments: loop {
            let Some(bytes) = self.read_segment(index).await? else {
                self.check_unreadable(index, epoch).await?;
                break;
            };
            let mut off = SEGMENT_HEADER_SIZE;
            loop {
                let lsn = index * seg_size + off;
                if seg_size - off < RECORD_HEADER_SIZE as u64 {
                    last = Some((index, off, bytes));
                    index += 1;
                    end = index * seg_size + SEGMENT_HEADER_SIZE;
                    continue 'segments;
                }
                match decode_frame(&bytes[off as usize..], Lsn(lsn)) {
                    Some((r, size)) if r.epoch >= epoch => {
                        epoch = r.epoch;
                        proven = r.durable_before.0;
                        let size = size as u64;
                        if r.kind == RecordKind::SEGMENT_END {
                            last = Some((index, off + size, bytes));
                            index += 1;
                            end = index * seg_size + SEGMENT_HEADER_SIZE;
                            continue 'segments;
                        }
                        records.push(r);
                        off += size;
                    }
                    _ => {
                        end = lsn;
                        let block = off - off % ALIGN;
                        tail = bytes[block as usize..off as usize].to_vec();
                        self.check_tail(&bytes, index, off, epoch).await?;
                        if off > SEGMENT_HEADER_SIZE {
                            last = Some((index, off, bytes));
                        }
                        break 'segments;
                    }
                }
            }
        }
        if let Some((segment, to, bytes)) = last {
            self.make_durable(segment, proven, to, &bytes).await?;
        }
        let redo_start = records
            .iter()
            .rev()
            .find(|r| r.kind == RecordKind::CHECKPOINT && r.body.len() == 8)
            .map(|r| {
                let mut b = [0u8; 8];
                b.copy_from_slice(&r.body);
                Lsn(u64::from_le_bytes(b))
            })
            .unwrap_or(Lsn(first_segment * seg_size + SEGMENT_HEADER_SIZE));
        records.retain(|r| r.lsn >= redo_start);

        // Resume writing at the end, in a new epoch so stale records beyond
        // the end are never mistaken for new ones.
        let mut s = lock(&self.state);
        s.epoch = epoch.saturating_add(1);
        s.next_lsn = end;
        s.durable = end;
        s.chunks.clear();
        let end_seg = end / seg_size;
        let end_off = end % seg_size;
        if !tail.is_empty() || end_off % ALIGN != 0 {
            s.chunks.push_back(Chunk {
                segment: end_seg,
                base: end_off - end_off % ALIGN,
                data: tail,
            });
        }
        drop(s);
        Ok(Recovered {
            redo_start,
            end: Lsn(end),
            records,
        })
    }

    /// Writes the end of the recovered log again and syncs it: the bytes of
    /// segment `index` from `proven`, the LSN up to which the log says it
    /// was durable, to offset `to`. A read can return what the system only
    /// holds in memory, because the process was killed before its sync or
    /// the sync failed. From here on these records count as durable, so
    /// they must be, or a power cut could take them back after changes that
    /// build on them reached the data file.
    async fn make_durable(&self, index: u64, proven: u64, to: u64, bytes: &[u8]) -> Result<()> {
        let from = proven
            .saturating_sub(index * self.config.segment_size)
            .max(SEGMENT_HEADER_SIZE);
        let from = from - from % ALIGN;
        let to = to.next_multiple_of(ALIGN);
        // Also makes the segment's header and directory entry durable.
        let file = self.segment_file(index).await?;
        write_all(&*file, &bytes[from as usize..to as usize], from).await?;
        file.sync_data().await?;
        Ok(())
    }

    /// The first valid record of epoch `epoch` or later in `bytes`, the
    /// start of segment `index`, at or after offset `from`, that `proves`
    /// accepts.
    fn find_record(
        &self,
        bytes: &[u8],
        index: u64,
        from: u64,
        epoch: u32,
        proves: impl Fn(&Record) -> bool,
    ) -> Option<Lsn> {
        let mut o = from.next_multiple_of(RECORD_ALIGN as u64);
        while o + RECORD_HEADER_SIZE as u64 <= bytes.len() as u64 {
            let lsn = Lsn(index * self.config.segment_size + o);
            if let Some(r) = decode_record(&bytes[o as usize..], lsn) {
                if r.epoch >= epoch && proves(&r) {
                    return Some(r.lsn);
                }
            }
            o += RECORD_ALIGN as u64;
        }
        None
    }

    /// Looks past an invalid record at `off` in segment `index` for a valid
    /// record that was written after the invalid position was durable. Such
    /// a record proves the damage is not a torn tail.
    async fn check_tail(&self, bytes: &[u8], index: u64, off: u64, epoch: u32) -> Result<()> {
        let at = index * self.config.segment_size + off;
        let proves = |r: &Record| r.durable_before.0 > at;
        let from = off + RECORD_ALIGN as u64;
        if let Some(later) = self.find_record(bytes, index, from, epoch, proves) {
            return Err(WalError::MidLogCorruption { at: Lsn(at), later });
        }
        let mut next = index + 1;
        while let Some(more) = self.segment_bytes(next).await? {
            if let Some(later) = self.find_record(&more, next, SEGMENT_HEADER_SIZE, epoch, proves) {
                return Err(WalError::MidLogCorruption { at: Lsn(at), later });
            }
            next += 1;
        }
        Ok(())
    }

    /// Tells a segment that was never made, or whose creation a crash cut
    /// short, from one that is damaged or missing. Its header is synced
    /// before its first record is written, and a segment is synced before
    /// the next one is made. So any record of this log in it or in a later
    /// segment proves that it was whole once.
    async fn check_unreadable(&self, index: u64, epoch: u32) -> Result<()> {
        let at = Lsn(index * self.config.segment_size + SEGMENT_HEADER_SIZE);
        let mut next = index;
        loop {
            match self.segment_bytes(next).await? {
                Some(bytes) => {
                    let found =
                        self.find_record(&bytes, next, SEGMENT_HEADER_SIZE, epoch, |_| true);
                    if let Some(later) = found {
                        return Err(WalError::MidLogCorruption { at, later });
                    }
                }
                // The segment itself may be the one that is missing.
                None if next == index => {}
                None => return Ok(()),
            }
            next += 1;
        }
    }
}
