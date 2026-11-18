//! The holdout split: a secret, deterministic 10% of QT3 test cases kept
//! out of day-to-day work, to measure whether fixes generalise.
//!
//! A test case is in the holdout when the first 8 bytes of
//! `SHA-256(seed || 0x00 || test-case name)`, read as a big-endian number,
//! fall in the lowest [`HOLDOUT_PER_MILLE`]/1000 of the range. The seed is a
//! CI secret (`QT3_HOLDOUT_SEED`, exposed to the runner as
//! [`HOLDOUT_SEED_ENV`]) and never appears in the repository, so the split
//! cannot be computed from it. Membership of a test never changes when other
//! tests are added or removed.
//!
//! Holdout reports carry counts only, never test names or failure reasons.

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

use sha2::{Digest, Sha256};

use crate::catalog::Catalog;

/// Environment variable holding the holdout seed.
pub const HOLDOUT_SEED_ENV: &str = "URDR_QT3_HOLDOUT_SEED";

/// Holdout share in thousandths (100 = 10%).
pub const HOLDOUT_PER_MILLE: u64 = 100;

/// Seeds shorter than this are rejected: a short seed could be guessed by
/// trying candidates against a published visible list.
pub const MIN_SEED_LEN: usize = 16;

/// Which test cases to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    /// Every test case. Needs no seed.
    All,
    /// Everything outside the holdout.
    Visible,
    /// The holdout only. Reports show counts, not names.
    Holdout,
}

impl Selection {
    /// Name used on the command line and in reports.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Selection::All => "all",
            Selection::Visible => "visible",
            Selection::Holdout => "holdout",
        }
    }
}

impl fmt::Display for Selection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Selection {
    type Err = String;

    fn from_str(s: &str) -> Result<Selection, String> {
        match s {
            "all" => Ok(Selection::All),
            "visible" => Ok(Selection::Visible),
            "holdout" => Ok(Selection::Holdout),
            other => Err(format!(
                "unknown selection `{other}` (all, visible, holdout)"
            )),
        }
    }
}

/// Whether `test_case` is in the holdout for `seed`.
#[must_use]
pub fn is_holdout(seed: &str, test_case: &str) -> bool {
    let mut h = Sha256::new();
    h.update(seed.as_bytes());
    h.update([0u8]);
    h.update(test_case.as_bytes());
    let digest = h.finalize();
    let mut first = [0u8; 8];
    first.copy_from_slice(&digest[..8]);
    let x = u64::from_be_bytes(first);
    // x / 2^64 < per_mille / 1000, without floating point.
    u128::from(x) * 1000 < u128::from(HOLDOUT_PER_MILLE) << 64
}

/// Reads the seed from [`HOLDOUT_SEED_ENV`].
///
/// # Errors
/// If it is unset or shorter than [`MIN_SEED_LEN`].
pub fn seed_from_env() -> Result<String, String> {
    let seed = std::env::var(HOLDOUT_SEED_ENV).map_err(|_| {
        format!("{HOLDOUT_SEED_ENV} is not set; the holdout split needs the CI secret")
    })?;
    if seed.len() < MIN_SEED_LEN {
        return Err(format!(
            "{HOLDOUT_SEED_ENV} must be at least {MIN_SEED_LEN} characters"
        ));
    }
    Ok(seed)
}

/// The test cases `selection` keeps, or `None` for all of them.
///
/// # Errors
/// If a seed is needed and missing.
pub fn select(
    catalog: &Catalog,
    selection: Selection,
    seed: Option<&str>,
) -> Result<Option<BTreeSet<String>>, String> {
    let want_holdout = match selection {
        Selection::All => return Ok(None),
        Selection::Visible => false,
        Selection::Holdout => true,
    };
    let Some(seed) = seed else {
        return Err(format!("selection `{selection}` needs {HOLDOUT_SEED_ENV}"));
    };
    Ok(Some(
        catalog
            .test_sets
            .iter()
            .flat_map(|s| &s.test_cases)
            .filter(|c| is_holdout(seed, &c.name) == want_holdout)
            .map(|c| c.name.clone())
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: &str = "an-example-seed-not-the-real-one";

    #[test]
    fn deterministic_and_seed_dependent() {
        assert_eq!(is_holdout(SEED, "fn-abs-1"), is_holdout(SEED, "fn-abs-1"));
        let a: Vec<bool> = (0..200)
            .map(|i| is_holdout(SEED, &format!("t{i}")))
            .collect();
        let b: Vec<bool> = (0..200)
            .map(|i| is_holdout("another-seed-value!!", &format!("t{i}")))
            .collect();
        assert_ne!(a, b);
    }

    #[test]
    fn about_ten_percent() {
        let n = 20_000;
        let held = (0..n)
            .filter(|i| is_holdout(SEED, &format!("case-{i}")))
            .count();
        let share = held as f64 / f64::from(n);
        assert!((0.09..0.11).contains(&share), "share {share}");
    }

    #[test]
    fn selection_parses() {
        assert_eq!("holdout".parse::<Selection>(), Ok(Selection::Holdout));
        assert!("x".parse::<Selection>().is_err());
    }
}
