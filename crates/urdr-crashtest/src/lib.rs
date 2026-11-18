//! Crash-injection and torn-write durability tests.
//!
//! Layer: test. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! A crash test runs a workload in a child process, kills it, restarts it
//! on the same data directory, and after every kill checks an invariant
//! supplied by the test. It works on Linux, macOS and Windows.
//!
//! The child is the test binary itself: [`CrashTest::run`] re-executes the
//! current test executable with `--exact <name>` and an environment
//! variable that makes the same call run the workload instead of the
//! harness. A test therefore needs nothing but a `#[test]` function:
//!
//! ```no_run
//! use urdr_crashtest::{CrashTest, Verify, Worker};
//!
//! fn workload(w: &mut Worker) {
//!     // Recover from w.dir(), then do work. Call w.ack(..) once an
//!     // operation is durable and w.crash_point() where a crash is
//!     // interesting.
//! }
//!
//! fn verify(v: &Verify) -> Result<(), String> {
//!     // Open v.dir() and check that every entry of v.acks() survived.
//!     Ok(())
//! }
//!
//! #[test]
//! fn my_store_survives_kills() {
//!     CrashTest::new("my_store_survives_kills").run(workload, verify);
//! }
//! ```
//!
//! # Kill modes
//!
//! Each round picks one, driven by the run's seed:
//!
//! - **Timer kill:** the parent kills the child after a random delay with
//!   `SIGKILL` (Unix) or `TerminateProcess` (Windows). Realistic, but the
//!   exact point depends on OS scheduling, so a seed reproduces the delays,
//!   not the precise instruction.
//! - **Crash point:** the child aborts at the *n*-th call to
//!   [`Worker::crash_point`]. Fully reproducible from the seed.
//!
//! A process kill loses nothing the OS already accepted: page-cache
//! contents survive. Power loss and torn sectors are the job of the
//! simulated disk in `urdr-sim`; this harness catches bugs in what the
//! process itself does (ordering of writes, missing `fsync` before
//! acknowledging, recovery of half-written files).
#![forbid(unsafe_code)]

use std::fmt;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Environment variable naming the test the child should run.
pub const CHILD_ENV: &str = "URDR_CRASHTEST_CHILD";
const DIR_ENV: &str = "URDR_CRASHTEST_DIR";
const ROUND_ENV: &str = "URDR_CRASHTEST_ROUND";
const SEED_ENV_CHILD: &str = "URDR_CRASHTEST_CHILD_SEED";
const CRASH_AT_ENV: &str = "URDR_CRASHTEST_CRASH_AT";
/// Environment variable to replay one seed.
pub const SEED_ENV: &str = "URDR_CRASHTEST_SEED";
/// Environment variable overriding the number of rounds.
pub const ROUNDS_ENV: &str = "URDR_CRASHTEST_ROUNDS";
const ACK_PREFIX: &str = "URDR-CRASHTEST-ACK ";
const DONE_LINE: &str = "URDR-CRASHTEST-DONE";

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn parse_u64(s: &str) -> Option<u64> {
    let s = s.trim();
    match s.strip_prefix("0x") {
        Some(h) => u64::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    }
}

/// Handle given to the workload in the child process.
#[derive(Debug)]
pub struct Worker {
    dir: PathBuf,
    round: u64,
    seed: u64,
    crash_at: Option<u64>,
    crash_points: u64,
}

impl Worker {
    /// The data directory, shared by every round.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The round number, starting at 0.
    #[must_use]
    pub fn round(&self) -> u64 {
        self.round
    }

    /// A seed for this round, for workloads that want randomness.
    #[must_use]
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// Reports that an operation is durable. The verifier receives every
    /// acknowledgement made before the kill. `op` must not contain a
    /// newline.
    pub fn ack(&mut self, op: &str) {
        let mut out = std::io::stdout().lock();
        // If stdout is gone the parent is gone too; nothing to report to.
        let _ = writeln!(out, "{ACK_PREFIX}{op}");
        let _ = out.flush();
    }

    /// Marks a point where a crash is interesting. In crash-point rounds
    /// the child aborts here on the chosen call.
    pub fn crash_point(&mut self) {
        self.crash_points += 1;
        if self.crash_at == Some(self.crash_points) {
            std::process::abort();
        }
    }
}

/// What the verifier sees after a kill.
#[derive(Debug)]
pub struct Verify {
    dir: PathBuf,
    acks: Vec<String>,
    round: u64,
}

impl Verify {
    /// The data directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Every acknowledgement from every round so far, in order.
    #[must_use]
    pub fn acks(&self) -> &[String] {
        &self.acks
    }

    /// The round that was just killed.
    #[must_use]
    pub fn round(&self) -> u64 {
        self.round
    }
}

/// A failed crash test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashFailure {
    /// Test name.
    pub test: String,
    /// Seed that reproduces the run.
    pub seed: u64,
    /// Round that failed.
    pub round: u64,
    /// What went wrong.
    pub message: String,
    /// Data directory, kept for inspection.
    pub dir: PathBuf,
}

impl fmt::Display for CrashFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "crash test `{}` failed in round {} with seed {:#x}: {}\n  data kept in {}\n  replay with: {}={:#x} cargo test {}",
            self.test,
            self.round,
            self.seed,
            self.message,
            self.dir.display(),
            SEED_ENV,
            self.seed,
            self.test
        )
    }
}

impl std::error::Error for CrashFailure {}

/// How a round ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoundEnd {
    /// The parent killed the child after a delay.
    Killed,
    /// The child aborted at a crash point.
    CrashPoint,
    /// The workload finished before any crash.
    Finished,
}

/// Summary of a passing run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashReport {
    /// Seed of the run.
    pub seed: u64,
    /// How each round ended.
    pub rounds: Vec<RoundEnd>,
    /// Total acknowledgements.
    pub acks: usize,
}

/// A crash test. See the crate documentation.
#[derive(Debug, Clone)]
pub struct CrashTest {
    name: String,
    rounds: u64,
    seed: u64,
    min_delay: Duration,
    max_delay: Duration,
    max_crash_point: u64,
    round_timeout: Duration,
}

impl CrashTest {
    /// A crash test for the `#[test]` function called `name`. The name
    /// must match the function name, because the child is started with
    /// `--exact <name>`.
    #[must_use]
    pub fn new(name: &str) -> Self {
        let seed = std::env::var(SEED_ENV)
            .ok()
            .and_then(|s| parse_u64(&s))
            .unwrap_or_else(|| {
                let t = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos() as u64);
                let mut s = t ^ u64::from(std::process::id());
                splitmix64(&mut s)
            });
        CrashTest {
            name: name.to_owned(),
            rounds: std::env::var(ROUNDS_ENV)
                .ok()
                .and_then(|s| parse_u64(&s))
                .unwrap_or(10),
            seed,
            min_delay: Duration::from_millis(5),
            max_delay: Duration::from_millis(200),
            max_crash_point: 200,
            round_timeout: Duration::from_secs(60),
        }
    }

    /// Number of kill-and-restart rounds.
    #[must_use]
    pub fn rounds(mut self, rounds: u64) -> Self {
        self.rounds = rounds;
        self
    }

    /// Fixes the seed (otherwise random, or `URDR_CRASHTEST_SEED`).
    #[must_use]
    pub fn seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }

    /// Range of delays before a timer kill.
    #[must_use]
    pub fn kill_delay(mut self, min: Duration, max: Duration) -> Self {
        self.min_delay = min;
        self.max_delay = max.max(min);
        self
    }

    /// Crash-point rounds abort at a call between 1 and `n`.
    #[must_use]
    pub fn max_crash_point(mut self, n: u64) -> Self {
        self.max_crash_point = n.max(1);
        self
    }

    /// Runs the test and panics with replay instructions on failure. In
    /// the child process it runs `workload` and exits instead.
    ///
    /// # Panics
    /// When the invariant fails or the harness cannot run the child.
    pub fn run(&self, workload: fn(&mut Worker), verify: fn(&Verify) -> Result<(), String>) {
        if let Err(f) = self.try_run(workload, verify) {
            panic!("{f}");
        }
    }

    /// Like [`CrashTest::run`], but returns the failure.
    ///
    /// # Errors
    /// The first failing round.
    pub fn try_run(
        &self,
        workload: fn(&mut Worker),
        verify: fn(&Verify) -> Result<(), String>,
    ) -> Result<CrashReport, CrashFailure> {
        if std::env::var(CHILD_ENV).as_deref() == Ok(self.name.as_str()) {
            run_child(workload);
        }
        self.run_parent(verify)
    }

    fn run_parent(
        &self,
        verify: fn(&Verify) -> Result<(), String>,
    ) -> Result<CrashReport, CrashFailure> {
        let dir = std::env::temp_dir().join(format!(
            "urdr-crashtest-{}-{}-{:x}",
            self.name,
            std::process::id(),
            self.seed
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let fail = |round: u64, message: String| CrashFailure {
            test: self.name.clone(),
            seed: self.seed,
            round,
            message,
            dir: dir.clone(),
        };
        std::fs::create_dir_all(&dir)
            .map_err(|e| fail(0, format!("cannot create data dir: {e}")))?;
        let exe = std::env::current_exe()
            .map_err(|e| fail(0, format!("cannot find test binary: {e}")))?;
        let mut rng = self.seed;
        let mut acks = Vec::new();
        let mut ends = Vec::new();
        for round in 0..self.rounds {
            let round_seed = splitmix64(&mut rng);
            let use_crash_point = splitmix64(&mut rng) % 2 == 0;
            let crash_at = use_crash_point.then(|| 1 + splitmix64(&mut rng) % self.max_crash_point);
            let span = (self.max_delay - self.min_delay).as_micros() as u64;
            let delay = self.min_delay + Duration::from_micros(splitmix64(&mut rng) % (span + 1));

            let mut cmd = Command::new(&exe);
            cmd.args([
                self.name.as_str(),
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_ENV, &self.name)
            .env(DIR_ENV, &dir)
            .env(ROUND_ENV, round.to_string())
            .env(SEED_ENV_CHILD, round_seed.to_string())
            .env_remove(SEED_ENV)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
            if let Some(k) = crash_at {
                cmd.env(CRASH_AT_ENV, k.to_string());
            }
            let mut child = cmd
                .spawn()
                .map_err(|e| fail(round, format!("cannot start child: {e}")))?;
            let Some(stdout) = child.stdout.take() else {
                let _ = child.kill();
                return Err(fail(round, "child has no stdout".into()));
            };
            let (tx, rx) = mpsc::channel();
            let reader = std::thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            });

            let start = Instant::now();
            let deadline = if crash_at.is_some() {
                self.round_timeout
            } else {
                delay
            };
            let mut killed = false;
            let status = loop {
                match child.try_wait() {
                    Ok(Some(s)) => break s,
                    Ok(None) => {}
                    Err(e) => return Err(fail(round, format!("cannot wait for child: {e}"))),
                }
                if start.elapsed() >= deadline {
                    if crash_at.is_some() {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(fail(round, "child did not finish or crash in time".into()));
                    }
                    let _ = child.kill();
                    killed = true;
                    match child.wait() {
                        Ok(s) => break s,
                        Err(e) => return Err(fail(round, format!("cannot reap child: {e}"))),
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            let _ = reader.join();
            let mut done = false;
            for line in rx.try_iter() {
                if let Some(op) = line.strip_prefix(ACK_PREFIX) {
                    acks.push(op.to_owned());
                } else if line == DONE_LINE {
                    done = true;
                }
            }
            let end = if done {
                if !status.success() {
                    return Err(fail(
                        round,
                        format!("workload finished but child exited with {status}"),
                    ));
                }
                RoundEnd::Finished
            } else if killed {
                RoundEnd::Killed
            } else if crash_at.is_some() && !status.success() {
                RoundEnd::CrashPoint
            } else {
                return Err(fail(
                    round,
                    format!("workload failed (exit status {status}); see its output above"),
                ));
            };
            ends.push(end);
            let v = Verify {
                dir: dir.clone(),
                acks: acks.clone(),
                round,
            };
            verify(&v)
                .map_err(|m| fail(round, format!("invariant violated after {end:?}: {m}")))?;
        }
        let _ = std::fs::remove_dir_all(&dir);
        Ok(CrashReport {
            seed: self.seed,
            rounds: ends,
            acks: acks.len(),
        })
    }
}

fn run_child(workload: fn(&mut Worker)) -> ! {
    let env = |k: &str| std::env::var(k).ok();
    let mut worker = Worker {
        dir: env(DIR_ENV).map(PathBuf::from).unwrap_or_default(),
        round: env(ROUND_ENV).and_then(|s| parse_u64(&s)).unwrap_or(0),
        seed: env(SEED_ENV_CHILD).and_then(|s| parse_u64(&s)).unwrap_or(0),
        crash_at: env(CRASH_AT_ENV).and_then(|s| parse_u64(&s)),
        crash_points: 0,
    };
    workload(&mut worker);
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{DONE_LINE}");
    let _ = out.flush();
    drop(out);
    std::process::exit(0);
}
