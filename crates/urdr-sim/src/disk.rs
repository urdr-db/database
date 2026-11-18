//! Simulated disk with injectable faults.
//!
//! The model follows what real storage stacks do, and how they fail:
//!
//! - Every file has a *visible* image (what reads return, the page cache)
//!   and a *durable* image (what survives a crash).
//! - A write updates the visible image at once and is queued as pending.
//! - `sync` moves a file's pending writes to its durable image, in order.
//! - A crash resolves every pending write independently and in random
//!   order: it survives whole, survives torn (a random subset of its
//!   sectors), or is dropped. Writes to a file are therefore reordered
//!   freely between syncs. Sectors are atomic.
//! - A file's *name* is durable separately from its contents: a create,
//!   rename or remove survives a crash only after `sync_dir` of the
//!   directory (or, through the name-based API, `sync` of the file). A
//!   file whose name was never made durable does not survive a crash; an
//!   unsynced rename or remove is undone. Contents live in inodes, so open
//!   handles follow a file across renames.
//! - `set_len` is queued like a write and resolved the same way at a crash.
//!
//! Faults, each with a probability in [`FaultConfig`]:
//!
//! - **Lost write:** the disk acknowledges a write and later drops it.
//!   It stays visible until the next crash, then is gone, even if a `sync`
//!   reported success.
//! - **Sync error:** `sync` fails, and the writes it covered are lost
//!   (the "fsyncgate" behaviour of Linux: the error is reported once and
//!   the dirty pages are discarded).
//! - **Full disk:** writes that would grow the disk past its capacity fail
//!   with [`DiskError::Full`].

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use crate::executor::SimHandle;
use crate::fs::SimFs;
use crate::rng::SimRng;

/// Fault probabilities and disk geometry for one run.
#[derive(Debug, Clone, PartialEq)]
pub struct FaultConfig {
    /// Atomic write unit in bytes. Torn writes split on these boundaries.
    pub sector_size: u64,
    /// Probability that an acknowledged write is silently lost.
    pub lost_write: f64,
    /// Probability that a `sync` fails and loses the writes it covered.
    pub sync_error: f64,
    /// Probability that a pending write survives a crash.
    pub crash_survive: f64,
    /// Probability that a surviving pending write is torn.
    pub torn_write: f64,
    /// Total bytes the disk can hold, or `None` for unlimited.
    pub capacity: Option<u64>,
    /// Shortest simulated latency of one operation.
    pub min_latency: Duration,
    /// Longest simulated latency of one operation.
    pub max_latency: Duration,
}

impl Default for FaultConfig {
    /// A well-behaved disk: crashes drop, tear and reorder unsynced writes,
    /// but nothing that was synced is ever lost.
    fn default() -> Self {
        FaultConfig {
            sector_size: 512,
            lost_write: 0.0,
            sync_error: 0.0,
            crash_survive: 0.5,
            torn_write: 0.25,
            capacity: None,
            min_latency: Duration::from_micros(10),
            max_latency: Duration::from_micros(200),
        }
    }
}

impl FaultConfig {
    /// A disk with no faults and no latency. Crashes still drop unsynced
    /// writes.
    #[must_use]
    pub fn none() -> Self {
        FaultConfig {
            crash_survive: 0.0,
            torn_write: 0.0,
            min_latency: Duration::ZERO,
            max_latency: Duration::ZERO,
            ..FaultConfig::default()
        }
    }
}

/// Errors returned by simulated disk operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskError {
    /// The file does not exist.
    NotFound(String),
    /// The write would exceed the disk's capacity.
    Full,
    /// The operation failed with an I/O error.
    Io(String),
}

impl fmt::Display for DiskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiskError::NotFound(name) => write!(f, "file not found: {name}"),
            DiskError::Full => f.write_str("disk full"),
            DiskError::Io(msg) => write!(f, "I/O error: {msg}"),
        }
    }
}

impl std::error::Error for DiskError {}

/// Counts of faults injected so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FaultStats {
    /// Writes marked as lost.
    pub lost_writes: u64,
    /// Sync calls that failed.
    pub sync_errors: u64,
    /// Writes rejected because the disk was full.
    pub full_errors: u64,
    /// Pending writes dropped by a crash.
    pub crash_dropped: u64,
    /// Pending writes torn by a crash.
    pub crash_torn: u64,
    /// Crashes simulated.
    pub crashes: u64,
}

/// Identifies a file's contents independently of its names, like an inode.
pub(crate) type Ino = u64;

#[derive(Debug, Clone)]
enum PendingOp {
    Write {
        offset: u64,
        data: Vec<u8>,
        lost: bool,
    },
    SetLen(u64),
}

#[derive(Debug, Default)]
struct Inode {
    visible: Vec<u8>,
    durable: Vec<u8>,
    pending: Vec<PendingOp>,
}

#[derive(Debug)]
struct DiskState {
    inodes: BTreeMap<Ino, Inode>,
    next_ino: Ino,
    /// Directory entries as the running system sees them.
    visible_names: BTreeMap<PathBuf, Ino>,
    /// Directory entries that survive a crash.
    durable_names: BTreeMap<PathBuf, Ino>,
    /// Bumped by every crash; handles from before a crash are stale.
    generation: u64,
    /// Injected failures for the next sync of any file.
    fail_any_sync: u32,
    /// Injected failures for the next sync of particular files.
    fail_sync_of: BTreeMap<Ino, u32>,
    faults: FaultConfig,
    rng: SimRng,
    stats: FaultStats,
}

/// A simulated disk shared by every task in a run. Clones share state.
#[derive(Clone)]
pub struct SimDisk {
    state: Rc<RefCell<DiskState>>,
    handle: SimHandle,
}

impl fmt::Debug for SimDisk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = self.state.borrow();
        f.debug_struct("SimDisk")
            .field("files", &s.visible_names.len())
            .field("stats", &s.stats)
            .finish()
    }
}

pub(crate) fn name_hash(name: &Path) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for b in name.to_string_lossy().bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

fn apply(image: &mut Vec<u8>, offset: u64, data: &[u8]) {
    let Ok(start) = usize::try_from(offset) else {
        return;
    };
    let end = start + data.len();
    if image.len() < end {
        image.resize(end, 0);
    }
    image[start..end].copy_from_slice(data);
}

fn resize(image: &mut Vec<u8>, len: u64) {
    image.resize(usize::try_from(len).unwrap_or(usize::MAX), 0);
}

fn not_found(name: &Path) -> DiskError {
    DiskError::NotFound(name.to_string_lossy().into_owned())
}

impl DiskState {
    fn lookup(&self, name: &Path) -> Result<Ino, DiskError> {
        self.visible_names
            .get(name)
            .copied()
            .ok_or_else(|| not_found(name))
    }

    fn create_entry(&mut self, name: &Path) -> Ino {
        if let Some(ino) = self.visible_names.get(name) {
            return *ino;
        }
        let ino = self.next_ino;
        self.next_ino += 1;
        self.inodes.insert(ino, Inode::default());
        self.visible_names.insert(name.to_path_buf(), ino);
        ino
    }

    fn inode(&self, ino: Ino) -> Result<&Inode, DiskError> {
        self.inodes
            .get(&ino)
            .ok_or_else(|| DiskError::Io("stale file handle".into()))
    }

    /// Bytes in use by files that have a name.
    fn used(&self) -> u64 {
        self.visible_names
            .values()
            .filter_map(|ino| self.inodes.get(ino))
            .map(|f| f.visible.len() as u64)
            .sum()
    }

    fn check_capacity(&mut self, ino: Ino, new_len: u64) -> Result<(), DiskError> {
        let Some(cap) = self.faults.capacity else {
            return Ok(());
        };
        let file_len = self.inodes.get(&ino).map_or(0, |f| f.visible.len() as u64);
        let growth = new_len.saturating_sub(file_len);
        if growth > 0 && self.used().saturating_add(growth) > cap {
            self.stats.full_errors += 1;
            return Err(DiskError::Full);
        }
        Ok(())
    }

    fn write(&mut self, ino: Ino, offset: u64, data: &[u8]) -> Result<(), DiskError> {
        self.inode(ino)?;
        self.check_capacity(ino, offset.saturating_add(data.len() as u64))?;
        let lost = self.rng.chance(self.faults.lost_write);
        if lost {
            self.stats.lost_writes += 1;
        }
        let Some(file) = self.inodes.get_mut(&ino) else {
            return Err(DiskError::Io("stale file handle".into()));
        };
        apply(&mut file.visible, offset, data);
        file.pending.push(PendingOp::Write {
            offset,
            data: data.to_vec(),
            lost,
        });
        Ok(())
    }

    fn set_len(&mut self, ino: Ino, len: u64) -> Result<(), DiskError> {
        self.inode(ino)?;
        self.check_capacity(ino, len)?;
        let Some(file) = self.inodes.get_mut(&ino) else {
            return Err(DiskError::Io("stale file handle".into()));
        };
        resize(&mut file.visible, len);
        file.pending.push(PendingOp::SetLen(len));
        Ok(())
    }

    fn take_injected_failure(&mut self, ino: Ino) -> bool {
        if let Some(n) = self.fail_sync_of.get_mut(&ino) {
            *n -= 1;
            if *n == 0 {
                self.fail_sync_of.remove(&ino);
            }
            return true;
        }
        if self.fail_any_sync > 0 {
            self.fail_any_sync -= 1;
            return true;
        }
        false
    }

    fn sync(&mut self, ino: Ino, name: &Path) -> Result<(), DiskError> {
        self.inode(ino)?;
        let fail = self.take_injected_failure(ino) | self.rng.chance(self.faults.sync_error);
        let Some(file) = self.inodes.get_mut(&ino) else {
            return Err(DiskError::Io("stale file handle".into()));
        };
        let pending = std::mem::take(&mut file.pending);
        if fail {
            self.stats.sync_errors += 1;
            return Err(DiskError::Io(format!(
                "injected sync failure on {}",
                name.display()
            )));
        }
        for op in pending {
            match op {
                PendingOp::Write { lost: true, .. } => {}
                PendingOp::Write { offset, data, .. } => apply(&mut file.durable, offset, &data),
                PendingOp::SetLen(len) => resize(&mut file.durable, len),
            }
        }
        Ok(())
    }

    fn sync_dir(&mut self, dir: &Path) {
        let in_dir = |p: &PathBuf| p.parent() == Some(dir);
        let names: Vec<PathBuf> = self
            .visible_names
            .keys()
            .chain(self.durable_names.keys())
            .filter(|p| in_dir(p))
            .cloned()
            .collect();
        for name in names {
            match self.visible_names.get(&name) {
                Some(ino) => {
                    self.durable_names.insert(name, *ino);
                }
                None => {
                    self.durable_names.remove(&name);
                }
            }
        }
    }
}

impl SimDisk {
    pub(crate) fn new(handle: SimHandle, faults: FaultConfig) -> Self {
        let rng = handle.fork_rng();
        SimDisk {
            state: Rc::new(RefCell::new(DiskState {
                inodes: BTreeMap::new(),
                next_ino: 1,
                visible_names: BTreeMap::new(),
                durable_names: BTreeMap::new(),
                generation: 0,
                fail_any_sync: 0,
                fail_sync_of: BTreeMap::new(),
                faults,
                rng,
                stats: FaultStats::default(),
            })),
            handle,
        }
    }

    /// The disk as an [`urdr_io::Fs`], for code written against `urdr-io`.
    #[must_use]
    pub fn fs(&self) -> SimFs {
        SimFs::new(self.clone())
    }

    /// The fault configuration in force.
    #[must_use]
    pub fn faults(&self) -> FaultConfig {
        self.state.borrow().faults.clone()
    }

    /// Replaces the fault configuration. Takes effect for later operations.
    pub fn set_faults(&self, faults: FaultConfig) {
        self.state.borrow_mut().faults = faults;
    }

    /// Faults injected so far.
    #[must_use]
    pub fn stats(&self) -> FaultStats {
        self.state.borrow().stats
    }

    /// Makes the next sync of any file fail, as an injected sync error
    /// does: the writes it covered are lost, and an [`urdr_io::File`] that
    /// sees the error is poisoned. Calls add up.
    pub fn fail_next_sync(&self) {
        self.state.borrow_mut().fail_any_sync += 1;
    }

    /// Makes the next sync of the file now named `name` fail, even if it is
    /// renamed first. Calls add up.
    ///
    /// # Errors
    /// [`DiskError::NotFound`] if the file does not exist.
    pub fn fail_next_sync_of(&self, name: impl AsRef<Path>) -> Result<(), DiskError> {
        let mut s = self.state.borrow_mut();
        let ino = s.lookup(name.as_ref())?;
        *s.fail_sync_of.entry(ino).or_insert(0) += 1;
        Ok(())
    }

    pub(crate) async fn latency(&self) {
        let (lo, hi) = {
            let s = self.state.borrow();
            (s.faults.min_latency, s.faults.max_latency)
        };
        let lo = u64::try_from(lo.as_nanos()).unwrap_or(u64::MAX);
        let hi = u64::try_from(hi.as_nanos()).unwrap_or(u64::MAX);
        let ns = self.state.borrow_mut().rng.range_inclusive(lo, hi);
        if ns > 0 {
            self.handle.sleep(Duration::from_nanos(ns)).await;
        }
    }

    pub(crate) fn trace(&self, value: u64) {
        self.handle.trace(value);
    }

    /// Whether `name` exists.
    #[must_use]
    pub fn exists(&self, name: impl AsRef<Path>) -> bool {
        self.state
            .borrow()
            .visible_names
            .contains_key(name.as_ref())
    }

    /// Names of all files, in sorted order.
    #[must_use]
    pub fn list(&self) -> Vec<String> {
        self.state
            .borrow()
            .visible_names
            .keys()
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    }

    /// Visible length of `name`.
    ///
    /// # Errors
    /// [`DiskError::NotFound`] if the file does not exist.
    pub fn len(&self, name: impl AsRef<Path>) -> Result<u64, DiskError> {
        let s = self.state.borrow();
        let ino = s.lookup(name.as_ref())?;
        Ok(s.inode(ino)?.visible.len() as u64)
    }

    /// Creates `name` if it does not exist. The file survives a crash only
    /// after [`sync`](Self::sync), or [`sync_dir`](Self::sync_dir) of its
    /// directory.
    pub async fn create(&self, name: impl AsRef<Path>) {
        let name = name.as_ref();
        self.latency().await;
        self.trace(0xC0 ^ name_hash(name));
        self.state.borrow_mut().create_entry(name);
    }

    /// Reads up to `len` bytes from `offset`. Returns fewer bytes at the
    /// end of the file.
    ///
    /// # Errors
    /// [`DiskError::NotFound`] if the file does not exist.
    pub async fn read(
        &self,
        name: impl AsRef<Path>,
        offset: u64,
        len: usize,
    ) -> Result<Vec<u8>, DiskError> {
        let name = name.as_ref();
        self.latency().await;
        self.trace(0xAD ^ name_hash(name) ^ offset.rotate_left(17));
        let s = self.state.borrow();
        let ino = s.lookup(name)?;
        Ok(read_image(&s.inode(ino)?.visible, offset, len).to_vec())
    }

    /// Writes `data` at `offset`, creating the file if needed. The data is
    /// visible at once and durable after the next successful `sync`,
    /// unless the write is lost.
    ///
    /// # Errors
    /// [`DiskError::Full`] if the disk would exceed its capacity.
    pub async fn write(
        &self,
        name: impl AsRef<Path>,
        offset: u64,
        data: &[u8],
    ) -> Result<(), DiskError> {
        let name = name.as_ref();
        self.latency().await;
        self.trace(
            0x3E ^ name_hash(name) ^ offset.rotate_left(17) ^ (data.len() as u64).rotate_left(41),
        );
        let mut s = self.state.borrow_mut();
        let ino = s.create_entry(name);
        s.write(ino, offset, data)
    }

    /// Makes every earlier write to `name` durable, and makes the file's
    /// name durable too (a shortcut for `sync_data` followed by `sync_dir`
    /// of its directory, for tests that do not model directories).
    ///
    /// # Errors
    /// [`DiskError::NotFound`] if the file does not exist, and
    /// [`DiskError::Io`] if an injected sync error fires; the writes this
    /// sync covered are then lost.
    pub async fn sync(&self, name: impl AsRef<Path>) -> Result<(), DiskError> {
        let name = name.as_ref();
        self.latency().await;
        self.trace(0x5C ^ name_hash(name));
        let mut s = self.state.borrow_mut();
        let ino = s.lookup(name)?;
        s.sync(ino, name)?;
        s.durable_names.insert(name.to_path_buf(), ino);
        Ok(())
    }

    /// Makes the creations, renames and removals of files directly inside
    /// `dir` durable.
    pub async fn sync_dir(&self, dir: impl AsRef<Path>) {
        let dir = dir.as_ref();
        self.latency().await;
        self.trace(0xD5 ^ name_hash(dir));
        self.state.borrow_mut().sync_dir(dir);
    }

    /// Removes `name`. The file is gone for good after `sync_dir` of its
    /// directory; before that, a crash brings it back. Open handles keep
    /// working until the next crash.
    ///
    /// # Errors
    /// [`DiskError::NotFound`] if the file does not exist.
    pub async fn remove(&self, name: impl AsRef<Path>) -> Result<(), DiskError> {
        let name = name.as_ref();
        self.latency().await;
        self.trace(0x4E ^ name_hash(name));
        let mut s = self.state.borrow_mut();
        s.visible_names
            .remove(name)
            .map(|_| ())
            .ok_or_else(|| not_found(name))
    }

    /// Renames `from` to `to`, replacing `to` if it exists. Durable after
    /// `sync_dir` of both directories; before that, a crash undoes it.
    ///
    /// # Errors
    /// [`DiskError::NotFound`] if `from` does not exist.
    pub async fn rename(
        &self,
        from: impl AsRef<Path>,
        to: impl AsRef<Path>,
    ) -> Result<(), DiskError> {
        let (from, to) = (from.as_ref(), to.as_ref());
        self.latency().await;
        self.trace(0x2A ^ name_hash(from) ^ name_hash(to).rotate_left(29));
        let mut s = self.state.borrow_mut();
        let ino = s
            .visible_names
            .remove(from)
            .ok_or_else(|| not_found(from))?;
        s.visible_names.insert(to.to_path_buf(), ino);
        Ok(())
    }

    // Handle-level operations used by `SimFile`. They take no latency and
    // leave no trace; the caller does both.

    pub(crate) fn open_ino(&self, name: &Path, create: bool) -> Result<(Ino, u64), DiskError> {
        let mut s = self.state.borrow_mut();
        let ino = match s.lookup(name) {
            Ok(ino) => ino,
            Err(e) if !create => return Err(e),
            Err(_) => s.create_entry(name),
        };
        Ok((ino, s.generation))
    }

    pub(crate) fn check_handle(&self, ino: Ino, generation: u64) -> Result<(), DiskError> {
        let s = self.state.borrow();
        if s.generation != generation {
            return Err(DiskError::Io(
                "stale file handle from before a crash".into(),
            ));
        }
        s.inode(ino).map(|_| ())
    }

    pub(crate) fn read_ino(
        &self,
        ino: Ino,
        offset: u64,
        out: &mut [u8],
    ) -> Result<bool, DiskError> {
        let s = self.state.borrow();
        let image = &s.inode(ino)?.visible;
        let got = read_image(image, offset, out.len());
        if got.len() < out.len() {
            return Ok(false);
        }
        out.copy_from_slice(got);
        Ok(true)
    }

    pub(crate) fn write_ino(&self, ino: Ino, offset: u64, data: &[u8]) -> Result<(), DiskError> {
        self.state.borrow_mut().write(ino, offset, data)
    }

    pub(crate) fn set_len_ino(&self, ino: Ino, len: u64) -> Result<(), DiskError> {
        self.state.borrow_mut().set_len(ino, len)
    }

    pub(crate) fn sync_ino(&self, ino: Ino, name: &Path) -> Result<(), DiskError> {
        self.state.borrow_mut().sync(ino, name)
    }

    pub(crate) fn size_ino(&self, ino: Ino) -> Result<u64, DiskError> {
        Ok(self.state.borrow().inode(ino)?.visible.len() as u64)
    }

    /// Simulates power loss: resolves every pending write as described in
    /// the module documentation, restores the durable directory entries and
    /// resets every visible image to its durable image. Handles opened
    /// before the crash stop working. Call it after
    /// [`SimHandle::kill_all_tasks`], or use [`crate::Sim::crash`], which
    /// does both.
    pub fn crash(&self) {
        let mut guard = self.state.borrow_mut();
        let s = &mut *guard;
        s.stats.crashes += 1;
        s.generation += 1;
        s.fail_any_sync = 0;
        s.fail_sync_of.clear();
        let mut trace = 0xC4A5_u64;
        let inos: Vec<Ino> = s.inodes.keys().copied().collect();
        for ino in inos {
            let Some(file) = s.inodes.get_mut(&ino) else {
                continue;
            };
            let mut pending = std::mem::take(&mut file.pending);
            // Random persistence order: Fisher-Yates shuffle.
            for i in (1..pending.len()).rev() {
                let j = usize::try_from(s.rng.below(i as u64 + 1)).unwrap_or(0);
                pending.swap(i, j);
            }
            for op in pending {
                let (offset, data) = match op {
                    PendingOp::SetLen(len) => {
                        if s.rng.chance(s.faults.crash_survive) {
                            resize(&mut file.durable, len);
                            trace = trace.rotate_left(1) ^ 4;
                        } else {
                            s.stats.crash_dropped += 1;
                            trace = trace.rotate_left(1) ^ 1;
                        }
                        continue;
                    }
                    PendingOp::Write { offset, data, lost } => {
                        if lost || !s.rng.chance(s.faults.crash_survive) {
                            s.stats.crash_dropped += 1;
                            trace = trace.rotate_left(1) ^ 1;
                            continue;
                        }
                        (offset, data)
                    }
                };
                if s.rng.chance(s.faults.torn_write) {
                    s.stats.crash_torn += 1;
                    let sector = s.faults.sector_size.max(1);
                    let end = offset + data.len() as u64;
                    let mut at = offset;
                    while at < end {
                        let next = ((at / sector) + 1) * sector;
                        let chunk_end = next.min(end);
                        if s.rng.chance(0.5) {
                            let a = usize::try_from(at - offset).unwrap_or(0);
                            let b = usize::try_from(chunk_end - offset).unwrap_or(0);
                            apply(&mut file.durable, at, &data[a..b]);
                        }
                        at = chunk_end;
                    }
                    trace = trace.rotate_left(1) ^ 2;
                } else {
                    apply(&mut file.durable, offset, &data);
                    trace = trace.rotate_left(1) ^ 3;
                }
            }
        }
        s.visible_names = s.durable_names.clone();
        let live: BTreeSet<Ino> = s.durable_names.values().copied().collect();
        s.inodes.retain(|ino, _| live.contains(ino));
        for f in s.inodes.values_mut() {
            f.visible = f.durable.clone();
        }
        drop(guard);
        self.trace(trace);
    }
}

fn read_image(image: &[u8], offset: u64, len: usize) -> &[u8] {
    let start = usize::try_from(offset)
        .unwrap_or(usize::MAX)
        .min(image.len());
    let end = start.saturating_add(len).min(image.len());
    &image[start..end]
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    fn disk(seed: u64, faults: FaultConfig) -> (SimHandle, SimDisk) {
        let h = SimHandle::new(SimRng::new(seed));
        let d = SimDisk::new(h.clone(), faults);
        (h, d)
    }

    #[test]
    fn write_read_sync_crash() {
        let (h, d) = disk(1, FaultConfig::none());
        let d2 = d.clone();
        h.block_on(async move {
            d2.write("a", 0, b"hello").await.unwrap();
            assert_eq!(d2.read("a", 0, 10).await.unwrap(), b"hello");
            d2.sync("a").await.unwrap();
            d2.write("a", 5, b" world").await.unwrap();
        })
        .unwrap();
        d.crash();
        let d2 = d.clone();
        let data = h
            .block_on(async move { d2.read("a", 0, 100).await.unwrap() })
            .unwrap();
        assert_eq!(data, b"hello");
    }

    #[test]
    fn unsynced_file_vanishes_on_crash() {
        let (h, d) = disk(1, FaultConfig::none());
        let d2 = d.clone();
        h.block_on(async move { d2.write("tmp", 0, b"x").await.unwrap() })
            .unwrap();
        d.crash();
        assert!(!d.exists("tmp"));
    }

    #[test]
    fn crash_can_tear_writes_on_sector_boundaries() {
        let faults = FaultConfig {
            crash_survive: 1.0,
            torn_write: 1.0,
            ..FaultConfig::none()
        };
        let mut saw_torn = false;
        for seed in 0..50 {
            let (h, d) = disk(seed, faults.clone());
            let d2 = d.clone();
            h.block_on(async move {
                d2.write("f", 0, &[0u8; 2048]).await.unwrap();
                d2.sync("f").await.unwrap();
                d2.write("f", 0, &[1u8; 2048]).await.unwrap();
            })
            .unwrap();
            d.crash();
            let d2 = d.clone();
            let data = h
                .block_on(async move { d2.read("f", 0, 2048).await.unwrap() })
                .unwrap();
            for sector in data.chunks(512) {
                assert!(
                    sector.iter().all(|b| *b == sector[0]),
                    "sector torn internally"
                );
            }
            if data.contains(&0) && data.contains(&1) {
                saw_torn = true;
            }
        }
        assert!(saw_torn);
    }

    #[test]
    fn lost_write_survives_sync_but_not_crash() {
        let faults = FaultConfig {
            lost_write: 1.0,
            ..FaultConfig::none()
        };
        let (h, d) = disk(1, faults);
        let d2 = d.clone();
        h.block_on(async move {
            d2.write("f", 0, b"a").await.unwrap();
            d2.sync("f").await.unwrap();
            assert_eq!(d2.read("f", 0, 1).await.unwrap(), b"a");
        })
        .unwrap();
        d.crash();
        let d2 = d.clone();
        let data = h
            .block_on(async move { d2.read("f", 0, 1).await.unwrap() })
            .unwrap();
        assert!(data.is_empty());
        assert_eq!(d.stats().lost_writes, 1);
    }

    #[test]
    fn sync_error_loses_covered_writes() {
        let faults = FaultConfig {
            sync_error: 1.0,
            ..FaultConfig::none()
        };
        let (h, d) = disk(1, faults);
        let d2 = d.clone();
        let r = h
            .block_on(async move {
                d2.write("f", 0, b"a").await.unwrap();
                d2.sync("f").await
            })
            .unwrap();
        assert!(matches!(r, Err(DiskError::Io(_))));
        d.crash();
        assert!(!d.exists("f"));
    }

    #[test]
    fn full_disk_rejects_growth() {
        let faults = FaultConfig {
            capacity: Some(10),
            ..FaultConfig::none()
        };
        let (h, d) = disk(1, faults);
        let d2 = d.clone();
        let r = h
            .block_on(async move {
                d2.write("f", 0, &[0; 8]).await.unwrap();
                d2.write("f", 0, &[1; 8]).await.unwrap();
                d2.write("f", 8, &[0; 8]).await
            })
            .unwrap();
        assert_eq!(r, Err(DiskError::Full));
    }
}
