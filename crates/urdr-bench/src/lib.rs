//! Benchmarks and the XMark document generator.
//!
//! Layer: test. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! - [`xmark`] generates XMark-shaped documents at any scale factor.
//! - `benches/parse.rs` is the parse-only baseline (criterion).
//! - The `urdr-bench-collect` binary gathers criterion results into one
//!   JSON file per commit for the nightly archive.
#![forbid(unsafe_code)]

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
