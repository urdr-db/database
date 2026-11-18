//! Generates the dictionary and TEI benchmark corpora, and checks their
//! shape against the fixtures.
//!
//! ```text
//! urdr-datagen dict <size> <dir> [--seed <n>]   # for example 1GB, 100MB, 1MB
//! urdr-datagen tei  <size> <dir> [--seed <n>]
//! urdr-datagen stats dict|tei <dir>             # compare with the fixture
//! ```
//!
//! Sizes use decimal units: 1 MB is 10^6 bytes.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use urdr_bench::Corpus;
use urdr_bench::stats::Stats;

const USAGE: &str = "usage: urdr-datagen dict|tei <size> <dir> [--seed <n>]\n       urdr-datagen stats dict|tei <dir>";

/// The tolerance and smallest element share checked by `stats`, as in
/// work package P1-30.
const TOLERANCE: f64 = 0.05;
const MIN_SHARE: f64 = 0.01;

fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_uppercase();
    let (num, mult) = [("GB", 1e9), ("MB", 1e6), ("KB", 1e3), ("B", 1.0)]
        .iter()
        .find_map(|(suf, m)| s.strip_suffix(suf).map(|n| (n.to_owned(), *m)))
        .unwrap_or((s.clone(), 1.0));
    let n: f64 = num.trim().parse().ok()?;
    (n > 0.0).then(|| (n * mult).round() as u64)
}

fn corpus(s: &str) -> Option<Corpus> {
    match s {
        "dict" => Some(Corpus::Dictionary),
        "tei" => Some(Corpus::Tei),
        _ => None,
    }
}

fn generate(c: Corpus, size: u64, dir: &Path, seed: u64) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let (files, bytes) = c
        .generate(size, seed, |name, data| {
            std::fs::write(dir.join(name), data)
        })
        .map_err(|e| format!("cannot write: {e}"))?;
    println!("{files} files, {bytes} bytes in {}", dir.display());
    Ok(())
}

fn stats(c: Corpus, dir: &Path) -> Result<bool, String> {
    let reference = Stats::of(c.fixture().as_bytes()).map_err(|e| e.to_string())?;
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("cannot read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "xml"))
        .collect();
    paths.sort();
    let mut s = Stats::default();
    for p in &paths {
        let data = std::fs::read(p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
        s.add(&data).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    println!(
        "{} documents, {} bytes, {} elements, {} text bytes",
        s.documents, s.bytes, s.elements, s.text_bytes
    );
    let mut ok = true;
    for (name, r, a) in s.ratios(&reference, MIN_SHARE) {
        let dev = a / r - 1.0;
        let flag = if dev.abs() > TOLERANCE { "  OUT" } else { "" };
        ok &= dev.abs() <= TOLERANCE;
        println!(
            "{name:<28} {a:>10.4} {r:>10.4} {:>+7.2}%{flag}",
            dev * 100.0
        );
    }
    Ok(ok)
}

fn run(args: &[String]) -> Result<bool, String> {
    match args {
        [cmd, kind, dir] if cmd == "stats" => stats(corpus(kind).ok_or(USAGE)?, Path::new(dir)),
        [kind, size, dir, rest @ ..] => {
            let c = corpus(kind).ok_or(USAGE)?;
            let size = parse_size(size).ok_or_else(|| format!("bad size {size}"))?;
            let seed = match rest {
                [] => c.default_seed(),
                [flag, n] if flag == "--seed" => n.parse().map_err(|_| format!("bad seed {n}"))?,
                _ => return Err(USAGE.to_owned()),
            };
            generate(c, size, Path::new(dir), seed).map(|()| true)
        }
        _ => Err(USAGE.to_owned()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
