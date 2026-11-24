//! Gathers criterion results into one JSON document for the nightly
//! archive: `urdr-bench-collect <criterion-dir> <output-file>`.
//!
//! The commit, run date and runner are read from `GITHUB_SHA`,
//! `URDR_BENCH_DATE` and `RUNNER_OS` when set; the machine (processor,
//! cores, memory) is read from the system.

use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn collect(dir: &Path, out: &mut Vec<Value>) -> std::io::Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if path.file_name().is_some_and(|n| n == "new") {
            let (Some(bench), Some(est)) = (
                read_json(&path.join("benchmark.json")),
                read_json(&path.join("estimates.json")),
            ) else {
                continue;
            };
            out.push(json!({
                "id": bench["full_id"],
                "throughput": bench["throughput"],
                "mean_ns": est["mean"]["point_estimate"],
                "median_ns": est["median"]["point_estimate"],
                "std_dev_ns": est["std_dev"]["point_estimate"],
            }));
        } else if path
            .file_name()
            .is_some_and(|n| n != "base" && n != "change" && n != "report")
        {
            collect(&path, out)?;
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, output] = args.as_slice() else {
        eprintln!("usage: urdr-bench-collect <criterion-dir> <output-file>");
        return ExitCode::FAILURE;
    };
    let mut results = Vec::new();
    if let Err(e) = collect(Path::new(dir), &mut results) {
        eprintln!("cannot read {dir}: {e}");
        return ExitCode::FAILURE;
    }
    if results.is_empty() {
        eprintln!("no criterion results found in {dir}");
        return ExitCode::FAILURE;
    }
    let env = |k: &str| std::env::var(k).ok();
    let doc = json!({
        "commit": env("GITHUB_SHA"),
        "date": env("URDR_BENCH_DATE"),
        "runner": env("RUNNER_OS"),
        "machine": urdr_bench::machine::Machine::current().to_json(),
        "results": results,
    });
    let text = match serde_json::to_string_pretty(&doc) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cannot encode results: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = std::fs::write(output, text + "\n") {
        eprintln!("cannot write {output}: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
