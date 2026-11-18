//! Running a test over many seeds and replaying a failure from its seed.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::Sim;
use crate::disk::FaultConfig;
use crate::rng::splitmix64;

/// Environment variable that replays one seed instead of a sweep.
pub const SEED_ENV: &str = "URDR_SIM_SEED";
/// Environment variable that sets how many seeds a sweep runs.
pub const RUNS_ENV: &str = "URDR_SIM_RUNS";
/// Environment variable that changes the sweep's starting point, for
/// example to explore new seeds in a nightly job.
pub const BASE_SEED_ENV: &str = "URDR_SIM_BASE_SEED";

const DEFAULT_RUNS: u64 = 100;

/// A failed simulation run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimFailure {
    /// Name of the test.
    pub test: String,
    /// The seed that reproduces the failure.
    pub seed: u64,
    /// What went wrong: the test's error or panic message.
    pub message: String,
    /// The run's trace hash at the point of failure. Replaying the seed
    /// gives the same hash.
    pub trace_hash: u64,
}

impl fmt::Display for SimFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "simulation `{}` failed with seed {:#018x}: {}\n  replay with: {}={:#x} cargo test {}",
            self.test, self.seed, self.message, SEED_ENV, self.seed, self.test
        )
    }
}

impl std::error::Error for SimFailure {}

/// Result of one successful run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimReport {
    /// The seed that was run.
    pub seed: u64,
    /// Trace hash at the end of the run.
    pub trace_hash: u64,
}

fn parse_u64(s: &str) -> Option<u64> {
    let s = s.trim();
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(&hex.replace('_', ""), 16).ok(),
        None => s.replace('_', "").parse().ok(),
    }
}

fn env_u64(name: &str) -> Option<u64> {
    std::env::var(name).ok().and_then(|v| parse_u64(&v))
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        format!("panic: {s}")
    } else if let Some(s) = payload.downcast_ref::<String>() {
        format!("panic: {s}")
    } else {
        "panic with a non-string payload".to_owned()
    }
}

/// Runs `test` once with `seed` and `faults`. This is the replay entry
/// point: a seed from a [`SimFailure`] reproduces the same failure.
///
/// # Errors
/// A [`SimFailure`] if `test` returns an error or panics.
pub fn run_seed<F>(
    name: &str,
    seed: u64,
    faults: &FaultConfig,
    test: F,
) -> Result<SimReport, SimFailure>
where
    F: FnOnce(&mut Sim) -> Result<(), String>,
{
    let mut sim = Sim::with_faults(seed, faults.clone());
    let outcome = catch_unwind(AssertUnwindSafe(|| test(&mut sim)));
    let trace_hash = sim.handle().trace_hash();
    let message = match outcome {
        Ok(Ok(())) => return Ok(SimReport { seed, trace_hash }),
        Ok(Err(msg)) => msg,
        Err(payload) => panic_message(payload.as_ref()),
    };
    Err(SimFailure {
        test: name.to_owned(),
        seed,
        message,
        trace_hash,
    })
}

/// Runs a simulation test over many seeds.
///
/// By default it runs [`RUNS_ENV`] seeds (100 if unset) derived from a base
/// seed that depends only on the test name, so CI is deterministic. Set
/// [`SEED_ENV`] to replay a single seed, or [`BASE_SEED_ENV`] to explore a
/// different sweep.
#[derive(Debug, Clone)]
pub struct Runner {
    name: String,
    runs: u64,
    base_seed: u64,
    only_seed: Option<u64>,
    faults: FaultConfig,
    check_determinism: bool,
}

impl Runner {
    /// A runner for the test called `name`, reading the environment
    /// variables described on [`Runner`].
    #[must_use]
    pub fn new(name: &str) -> Self {
        let mut name_seed = 0u64;
        for b in name.bytes() {
            name_seed = (name_seed ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3);
        }
        Runner {
            name: name.to_owned(),
            runs: env_u64(RUNS_ENV).unwrap_or(DEFAULT_RUNS),
            base_seed: env_u64(BASE_SEED_ENV).unwrap_or(name_seed),
            only_seed: env_u64(SEED_ENV),
            faults: FaultConfig::default(),
            check_determinism: false,
        }
    }

    /// Sets the number of seeds, overriding [`RUNS_ENV`].
    #[must_use]
    pub fn runs(mut self, runs: u64) -> Self {
        self.runs = runs;
        self
    }

    /// Sets the fault configuration for every run.
    #[must_use]
    pub fn faults(mut self, faults: FaultConfig) -> Self {
        self.faults = faults;
        self
    }

    /// Runs each passing seed twice and fails if the trace hashes differ,
    /// which reveals hidden nondeterminism such as `HashMap` iteration
    /// order or real time.
    #[must_use]
    pub fn check_determinism(mut self, on: bool) -> Self {
        self.check_determinism = on;
        self
    }

    /// The seeds this runner will use.
    #[must_use]
    pub fn seeds(&self) -> Vec<u64> {
        if let Some(seed) = self.only_seed {
            return vec![seed];
        }
        let mut state = self.base_seed;
        (0..self.runs).map(|_| splitmix64(&mut state)).collect()
    }

    fn run_one<F>(&self, seed: u64, test: &F) -> Result<SimReport, SimFailure>
    where
        F: Fn(&mut Sim) -> Result<(), String>,
    {
        let report = run_seed(&self.name, seed, &self.faults, test)?;
        if self.check_determinism {
            let again = run_seed(&self.name, seed, &self.faults, test)?;
            if again.trace_hash != report.trace_hash {
                return Err(SimFailure {
                    test: self.name.clone(),
                    seed,
                    message: format!(
                        "nondeterminism: trace hash {:#x} then {:#x} for the same seed",
                        report.trace_hash, again.trace_hash
                    ),
                    trace_hash: again.trace_hash,
                });
            }
        }
        Ok(report)
    }

    /// Runs every seed and returns all failures.
    pub fn failures<F>(&self, test: F) -> Vec<SimFailure>
    where
        F: Fn(&mut Sim) -> Result<(), String>,
    {
        self.seeds()
            .into_iter()
            .filter_map(|seed| self.run_one(seed, &test).err())
            .collect()
    }

    /// Runs seeds until the first failure.
    ///
    /// # Errors
    /// The first [`SimFailure`].
    pub fn try_run<F>(&self, test: F) -> Result<u64, SimFailure>
    where
        F: Fn(&mut Sim) -> Result<(), String>,
    {
        let mut ran = 0;
        for seed in self.seeds() {
            self.run_one(seed, &test)?;
            ran += 1;
        }
        Ok(ran)
    }

    /// Runs every seed and panics with the replay instructions on the
    /// first failure. Use this in `#[test]` functions.
    ///
    /// # Panics
    /// When a run fails.
    pub fn run<F>(&self, test: F)
    where
        F: Fn(&mut Sim) -> Result<(), String>,
    {
        if let Err(failure) = self.try_run(test) {
            panic!("{failure}");
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    #[test]
    fn parses_hex_and_decimal() {
        assert_eq!(parse_u64("0x1f"), Some(31));
        assert_eq!(parse_u64("0X_10"), Some(16));
        assert_eq!(parse_u64("42"), Some(42));
        assert_eq!(parse_u64("nope"), None);
    }

    #[test]
    fn seeds_are_stable_per_name() {
        let a = Runner::new("x").runs(5);
        let b = Runner::new("x").runs(5);
        if a.only_seed.is_none() {
            assert_eq!(a.seeds(), b.seeds());
            assert_eq!(a.seeds().len(), 5);
            assert_ne!(Runner::new("y").runs(5).seeds(), a.seeds());
        }
    }

    #[test]
    fn panics_become_failures() {
        let r = run_seed("t", 9, &FaultConfig::none(), |_| panic!("boom"));
        let f = r.unwrap_err();
        assert_eq!(f.seed, 9);
        assert!(f.message.contains("boom"));
        assert!(f.to_string().contains("URDR_SIM_SEED=0x9"));
    }
}
