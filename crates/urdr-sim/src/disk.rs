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
//! - A file that was never synced does not survive a crash.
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
use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use crate::executor::SimHandle;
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

#[derive(Debug, Clone)]
struct PendingWrite {
    offset: u64,
    data: Vec<u8>,
    lost: bool,
}

#[derive(Debug, Default)]
struct FileState {
    visible: Vec<u8>,
    durable: Vec<u8>,
    pending: Vec<PendingWrite>,
    durable_exists: bool,
}

#[derive(Debug)]
struct DiskState {
    files: BTreeMap<String, FileState>,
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
            .field("files", &s.files.len())
            .field("stats", &s.stats)
            .finish()
    }
}

fn name_hash(name: &str) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for b in name.bytes() {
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

impl SimDisk {
    pub(crate) fn new(handle: SimHandle, faults: FaultConfig) -> Self {
        let rng = handle.fork_rng();
        SimDisk {
            state: Rc::new(RefCell::new(DiskState {
                files: BTreeMap::new(),
                faults,
                rng,
                stats: FaultStats::default(),
            })),
            handle,
        }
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

    async fn latency(&self) {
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

    /// Whether `name` exists.
    #[must_use]
    pub fn exists(&self, name: &str) -> bool {
        self.state.borrow().files.contains_key(name)
    }

    /// Names of all files, in sorted order.
    #[must_use]
    pub fn list(&self) -> Vec<String> {
        self.state.borrow().files.keys().cloned().collect()
    }

    /// Visible length of `name`.
    ///
    /// # Errors
    /// [`DiskError::NotFound`] if the file does not exist.
    pub fn len(&self, name: &str) -> Result<u64, DiskError> {
        self.state
            .borrow()
            .files
            .get(name)
            .map(|f| f.visible.len() as u64)
            .ok_or_else(|| DiskError::NotFound(name.to_owned()))
    }

    /// Creates `name` if it does not exist. The file itself survives a
    /// crash only after a `sync`.
    pub async fn create(&self, name: &str) {
        self.latency().await;
        self.handle.trace(0xC0 ^ name_hash(name));
        self.state
            .borrow_mut()
            .files
            .entry(name.to_owned())
            .or_default();
    }

    /// Reads up to `len` bytes from `offset`. Returns fewer bytes at the
    /// end of the file.
    ///
    /// # Errors
    /// [`DiskError::NotFound`] if the file does not exist.
    pub async fn read(&self, name: &str, offset: u64, len: usize) -> Result<Vec<u8>, DiskError> {
        self.latency().await;
        self.handle
            .trace(0xAD ^ name_hash(name) ^ offset.rotate_left(17));
        let s = self.state.borrow();
        let file = s
            .files
            .get(name)
            .ok_or_else(|| DiskError::NotFound(name.to_owned()))?;
        let start = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(file.visible.len());
        let end = start.saturating_add(len).min(file.visible.len());
        Ok(file.visible[start..end].to_vec())
    }

    /// Writes `data` at `offset`, creating the file if needed. The data is
    /// visible at once and durable after the next successful `sync`,
    /// unless the write is lost.
    ///
    /// # Errors
    /// [`DiskError::Full`] if the disk would exceed its capacity.
    pub async fn write(&self, name: &str, offset: u64, data: &[u8]) -> Result<(), DiskError> {
        self.latency().await;
        self.handle.trace(
            0x3E ^ name_hash(name) ^ offset.rotate_left(17) ^ (data.len() as u64).rotate_left(41),
        );
        let mut guard = self.state.borrow_mut();
        let s = &mut *guard;
        let end = offset.saturating_add(data.len() as u64);
        if let Some(cap) = s.faults.capacity {
            let current: u64 = s.files.values().map(|f| f.visible.len() as u64).sum();
            let file_len = s.files.get(name).map_or(0, |f| f.visible.len() as u64);
            let growth = end.saturating_sub(file_len);
            if current.saturating_add(growth) > cap {
                s.stats.full_errors += 1;
                return Err(DiskError::Full);
            }
        }
        let lost = s.rng.chance(s.faults.lost_write);
        if lost {
            s.stats.lost_writes += 1;
        }
        let file = s.files.entry(name.to_owned()).or_default();
        apply(&mut file.visible, offset, data);
        file.pending.push(PendingWrite {
            offset,
            data: data.to_vec(),
            lost,
        });
        Ok(())
    }

    /// Makes every earlier write to `name` durable.
    ///
    /// # Errors
    /// [`DiskError::NotFound`] if the file does not exist, and
    /// [`DiskError::Io`] if an injected sync error fires; the writes this
    /// sync covered are then lost.
    pub async fn sync(&self, name: &str) -> Result<(), DiskError> {
        self.latency().await;
        self.handle.trace(0x5C ^ name_hash(name));
        let mut guard = self.state.borrow_mut();
        let s = &mut *guard;
        if !s.files.contains_key(name) {
            return Err(DiskError::NotFound(name.to_owned()));
        }
        let fail = s.rng.chance(s.faults.sync_error);
        let Some(file) = s.files.get_mut(name) else {
            return Err(DiskError::NotFound(name.to_owned()));
        };
        let pending = std::mem::take(&mut file.pending);
        if fail {
            s.stats.sync_errors += 1;
            return Err(DiskError::Io(format!("injected sync failure on {name}")));
        }
        for w in pending.into_iter().filter(|w| !w.lost) {
            apply(&mut file.durable, w.offset, &w.data);
        }
        file.durable_exists = true;
        Ok(())
    }

    /// Simulates power loss: resolves every pending write as described in
    /// the module documentation and resets every visible image to its
    /// durable image. Call it after [`SimHandle::kill_all_tasks`], or use
    /// [`crate::Sim::crash`], which does both.
    pub fn crash(&self) {
        let mut guard = self.state.borrow_mut();
        let s = &mut *guard;
        s.stats.crashes += 1;
        let mut trace = 0xC4A5_u64;
        let names: Vec<String> = s.files.keys().cloned().collect();
        for name in names {
            let Some(file) = s.files.get_mut(&name) else {
                continue;
            };
            let mut pending = std::mem::take(&mut file.pending);
            // Random persistence order: Fisher-Yates shuffle.
            for i in (1..pending.len()).rev() {
                let j = usize::try_from(s.rng.below(i as u64 + 1)).unwrap_or(0);
                pending.swap(i, j);
            }
            for w in pending {
                let survives = !w.lost && s.rng.chance(s.faults.crash_survive);
                if !survives {
                    s.stats.crash_dropped += 1;
                    trace = trace.rotate_left(1) ^ 1;
                    continue;
                }
                if s.rng.chance(s.faults.torn_write) {
                    s.stats.crash_torn += 1;
                    let sector = s.faults.sector_size.max(1);
                    let end = w.offset + w.data.len() as u64;
                    let mut at = w.offset;
                    while at < end {
                        let next = ((at / sector) + 1) * sector;
                        let chunk_end = next.min(end);
                        if s.rng.chance(0.5) {
                            let a = usize::try_from(at - w.offset).unwrap_or(0);
                            let b = usize::try_from(chunk_end - w.offset).unwrap_or(0);
                            apply(&mut file.durable, at, &w.data[a..b]);
                            file.durable_exists = true;
                        }
                        at = chunk_end;
                    }
                    trace = trace.rotate_left(1) ^ 2;
                } else {
                    apply(&mut file.durable, w.offset, &w.data);
                    file.durable_exists = true;
                    trace = trace.rotate_left(1) ^ 3;
                }
            }
        }
        s.files.retain(|_, f| f.durable_exists);
        for f in s.files.values_mut() {
            f.visible = f.durable.clone();
        }
        drop(guard);
        self.handle.trace(trace);
    }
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
