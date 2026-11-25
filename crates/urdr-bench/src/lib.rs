//! Benchmarks and the benchmark data generators.
//!
//! Layer: test. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! - [`xmark`] generates XMark-shaped documents at any scale factor.
//! - [`dict`] and [`tei`] generate dictionary and TEI corpora shaped like
//!   the fixtures in `testdata/fixtures/`, from 1 MB to 1 GB.
//! - [`stats`] measures element and text ratios, to check generated data
//!   against the fixtures.
//! - `benches/parse.rs` is the parse-only baseline (criterion).
//! - [`machine`] describes the machine a benchmark ran on, saved with
//!   every result.
//! - The `urdr-bench-collect` binary gathers criterion results into one
//!   JSON file per commit for the nightly archive.
//! - The `urdr-evalbench` binary measures the work the query evaluator
//!   does per item (a loop turn, a call, a constructed element, a node on
//!   a path), in time and, with `scripts/evalbench-instructions.sh`, in
//!   CPU instructions.
#![forbid(unsafe_code)]

pub mod dict;
pub mod fixtures;
pub mod machine;
mod rng;
pub mod stats;
pub mod tei;
mod template;
mod words;
pub mod xmark;

use std::path::{Path, PathBuf};

/// Scale factors benchmarked by default.
pub const DEFAULT_SCALES: [f64; 2] = [0.01, 0.1];

/// Environment variable with a comma-separated list of scale factors,
/// for example `0.01,0.1,1`.
pub const SCALES_ENV: &str = "URDR_BENCH_SCALES";

/// Scale factors to benchmark: [`SCALES_ENV`] or [`DEFAULT_SCALES`].
#[must_use]
pub fn scales() -> Vec<f64> {
    std::env::var(SCALES_ENV)
        .ok()
        .map(|v| {
            v.split(',')
                .filter_map(|s| s.trim().parse().ok())
                .collect::<Vec<f64>>()
        })
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| DEFAULT_SCALES.to_vec())
}

/// Returns the path of the XMark document at `scale`, generating it under
/// `dir` on first use.
///
/// # Errors
/// I/O errors while generating.
pub fn xmark_file(dir: &Path, scale: f64) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("xmark-{scale}-{:x}.xml", xmark::DEFAULT_SEED));
    if !path.exists() {
        let tmp = path.with_extension("tmp");
        let file = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        xmark::generate(scale, xmark::DEFAULT_SEED, file)?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(path)
}

/// A generated corpus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Corpus {
    /// Dictionary data shaped like the Haller fixture ([`dict`]).
    Dictionary,
    /// TEI editions shaped like the Sermo fixture ([`tei`]).
    Tei,
}

impl Corpus {
    /// Short name used in directory names and on the command line.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Dictionary => "dict",
            Self::Tei => "tei",
        }
    }

    /// The fixture this corpus copies its shape from.
    #[must_use]
    pub fn fixture(self) -> &'static str {
        match self {
            Self::Dictionary => fixtures::HALLER,
            Self::Tei => fixtures::SERMO,
        }
    }

    /// The default seed.
    #[must_use]
    pub fn default_seed(self) -> u64 {
        match self {
            Self::Dictionary => dict::DEFAULT_SEED,
            Self::Tei => tei::DEFAULT_SEED,
        }
    }

    /// Generates about `target_bytes` of this corpus, passing each file to
    /// `sink`. Returns the number of files and bytes written.
    ///
    /// # Errors
    /// Errors from `sink`.
    pub fn generate<F>(self, target_bytes: u64, seed: u64, sink: F) -> std::io::Result<(u64, u64)>
    where
        F: FnMut(&str, &[u8]) -> std::io::Result<()>,
    {
        match self {
            Self::Dictionary => {
                dict::generate(target_bytes, seed, sink).map(|s| (s.files, s.bytes))
            }
            Self::Tei => tei::generate(target_bytes, seed, sink).map(|s| (s.files, s.bytes)),
        }
    }
}

/// Returns the directory holding `corpus` at about `target_bytes` with the
/// default seed, generating it under `dir` on first use.
///
/// # Errors
/// I/O errors while generating.
pub fn corpus_dir(dir: &Path, corpus: Corpus, target_bytes: u64) -> std::io::Result<PathBuf> {
    let path = dir.join(format!(
        "{}-{target_bytes}-{:x}",
        corpus.name(),
        corpus.default_seed()
    ));
    if !path.exists() {
        let tmp = path.with_extension("tmp");
        if tmp.exists() {
            std::fs::remove_dir_all(&tmp)?;
        }
        std::fs::create_dir_all(&tmp)?;
        corpus.generate(target_bytes, corpus.default_seed(), |name, bytes| {
            std::fs::write(tmp.join(name), bytes)
        })?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(path)
}
