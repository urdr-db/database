//! Deterministic simulation harness for storage and transactions.
//!
//! Layer: test. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! A simulation run is a function of one 64-bit seed. The seed drives:
//!
//! - the **scheduler** ([`SimHandle`]): a single-threaded async executor
//!   that picks the next ready task at random;
//! - the **clock** ([`SimInstant`]): simulated time that moves only when
//!   the executor moves it;
//! - the **disk** ([`SimDisk`]): files with a volatile cache, `sync`, and
//!   injectable faults (lost writes, torn writes, reordered persistence,
//!   sync errors, full disk), configured by [`FaultConfig`], with
//!   directory entries that are durable only after `sync_dir`;
//! - the same disk as an [`urdr_io::Fs`] ([`SimFs`]), so storage code
//!   written against `urdr-io` runs on it unchanged;
//! - any randomness the code under test asks for.
//!
//! Replaying a seed replays the run exactly. [`Runner`] sweeps many seeds
//! and, on failure, prints the seed and the command that reproduces it.
//!
//! # Rules for code under simulation
//!
//! Code run inside a simulation must take time, randomness, spawning and
//! I/O from the handles it is given. It must not spawn threads, read
//! `std::time`, use `tokio`, or iterate a `HashMap` with a random hasher
//! where the order affects behaviour. It must not hold a page latch or
//! other guard across `.await`; wrap such guards in a no-await zone
//! ([`SimHandle::no_await_zone`] or [`SimHandle::set_no_await_check`]) and
//! the executor fails any run that breaks the rule.
//!
//! # Example
//!
//! ```
//! use urdr_sim::{FaultConfig, Runner};
//!
//! Runner::new("doc_example").runs(10).faults(FaultConfig::default()).run(|sim| {
//!     let disk = sim.disk();
//!     sim.handle()
//!         .block_on(async move {
//!             disk.write("f", 0, b"data").await.map_err(|e| e.to_string())?;
//!             disk.sync("f").await.map_err(|e| e.to_string())
//!         })
//!         .map_err(|e| e.to_string())??;
//!     sim.crash();
//!     if sim.disk().len("f") == Ok(4) { Ok(()) } else { Err("synced data lost".into()) }
//! });
//! ```
#![forbid(unsafe_code)]

pub mod disk;
pub mod executor;
pub mod fs;
pub mod rng;
pub mod runner;
pub mod sync;

pub use disk::{DiskError, FaultConfig, FaultStats, SimDisk};
pub use executor::{JoinHandle, NoAwaitGuard, SimError, SimHandle, SimInstant};
pub use fs::{SimFile, SimFs};
pub use rng::SimRng;
pub use runner::{Runner, SimFailure, SimReport, run_seed};

/// One simulation run: an executor, a clock and a disk, all driven by one
/// seed.
#[derive(Debug)]
pub struct Sim {
    seed: u64,
    handle: SimHandle,
    disk: SimDisk,
}

impl Sim {
    /// A run with the default fault configuration.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self::with_faults(seed, FaultConfig::default())
    }

    /// A run with the given fault configuration.
    #[must_use]
    pub fn with_faults(seed: u64, faults: FaultConfig) -> Self {
        let mut root = SimRng::new(seed);
        let handle = SimHandle::new(root.fork());
        let disk = SimDisk::new(handle.clone(), faults);
        Sim { seed, handle, disk }
    }

    /// The seed of this run.
    #[must_use]
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The executor, clock and random number handle.
    #[must_use]
    pub fn handle(&self) -> SimHandle {
        self.handle.clone()
    }

    /// The simulated disk.
    #[must_use]
    pub fn disk(&self) -> SimDisk {
        self.disk.clone()
    }

    /// The simulated disk as an [`urdr_io::Fs`].
    #[must_use]
    pub fn fs(&self) -> SimFs {
        self.disk.fs()
    }

    /// Simulates a process crash and power loss: every task is dropped and
    /// the disk loses, tears or reorders unsynced writes. The disk keeps
    /// its durable contents, so a "restarted" workload can recover from it.
    pub fn crash(&self) {
        self.handle.kill_all_tasks();
        self.disk.crash();
    }
}
