//! Runs the W3C QT3 suite on BaseX or eXist-db through Urdr's QT3 runner,
//! for reference lines next to Urdr's pass rates (decision
//! `qt3-references`). See `docs/testing/comparison.md`.
//!
//! ```text
//! urdr-compare-qt3 (--basex host:port | --exist http://host:port) [--label NAME]
//!     [--spec XQ31] [--out DIR] [--suite DIR] [--set PREFIX]... [--select WHICH] [--budget SECS]
//! ```
//!
//! The password comes from `BASEX_PASSWORD` or `EXIST_PASSWORD`; the user
//! is `admin`. The reports have the same form as `urdr-qt3`'s, so the
//! chart script reads them the same way, plus `gaps.json`: per test set,
//! the tests the harness could not set up on the server.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::json;
use urdr_compare::exist::Exist;
use urdr_compare::qt3::{BaseXEngine, Engine, HARNESS_GAP, RemoteProcessor};
use urdr_qt3_runner::holdout::seed_from_env;
use urdr_qt3_runner::{
    Catalog, Detail, Outcome, Processor, QT3_COMMIT, RunInfo, RunOptions, Selection, Spec, qt3_dir,
    run_catalog, select, write_reports,
};

const USAGE: &str = "usage: urdr-compare-qt3 (--basex host:port | --exist http://host:port) \
[--label NAME] [--spec XQ31|XP31|...] [--out DIR] [--suite DIR] [--set PREFIX]... \
[--select all|visible|holdout] [--budget SECS]";

struct Args {
    basex: Option<String>,
    exist: Option<String>,
    label: Option<String>,
    spec: Spec,
    out: PathBuf,
    suite: PathBuf,
    sets: Vec<String>,
    selection: Selection,
    budget: Duration,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        basex: None,
        exist: None,
        label: None,
        spec: Spec::XQ31,
        out: PathBuf::from("target/qt3-reference"),
        suite: qt3_dir(),
        sets: Vec::new(),
        selection: Selection::All,
        budget: Duration::from_secs(60 * 60),
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| format!("{a} needs a value\n{USAGE}"))
        };
        match a.as_str() {
            "--basex" => args.basex = Some(value()?),
            "--exist" => args.exist = Some(value()?),
            "--label" => args.label = Some(value()?),
            "--spec" => args.spec = value()?.parse()?,
            "--out" => args.out = PathBuf::from(value()?),
            "--suite" => args.suite = PathBuf::from(value()?),
            "--set" => args.sets.push(value()?),
            "--select" => args.selection = value()?.parse()?,
            "--budget" => {
                let secs: u64 = value()?
                    .parse()
                    .map_err(|_| "--budget takes a number of seconds".to_owned())?;
                args.budget = Duration::from_secs(secs);
            }
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    if args.basex.is_some() == args.exist.is_some() {
        return Err(format!("name one server\n{USAGE}"));
    }
    Ok(args)
}

/// The engine, with the name it is reported under.
struct Named(Box<dyn Engine>, String);

impl Engine for Named {
    fn name(&self) -> String {
        self.1.clone()
    }

    fn dialect(&self) -> urdr_compare::qt3::Dialect {
        self.0.dialect()
    }

    fn query(&mut self, query: &str) -> Result<String, urdr_compare::Error> {
        self.0.query(query)
    }

    fn reset(&mut self) -> Result<(), urdr_compare::Error> {
        self.0.reset()
    }
}

fn engine(args: &Args) -> Result<Box<dyn Engine>, String> {
    let pass = |v: &str| std::env::var(v).unwrap_or_default();
    let engine: Box<dyn Engine> = if let Some(addr) = &args.basex {
        Box::new(BaseXEngine::connect(addr, "admin", &pass("BASEX_PASSWORD")).map_err(|e| e.0)?)
    } else if let Some(url) = &args.exist {
        Box::new(
            Exist::new(url, "admin", &pass("EXIST_PASSWORD"), "qt3")
                .map_err(|e| e.0)?
                .with_timeout(Duration::from_secs(60)),
        )
    } else {
        return Err(USAGE.into());
    };
    let name = args.label.clone().unwrap_or_else(|| engine.name());
    Ok(Box::new(Named(engine, name)))
}

fn main() -> ExitCode {
    // The runner and Urdr's parser recurse deeply on nested queries.
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(run)
        .map_or(ExitCode::FAILURE, |t| t.join().unwrap_or(ExitCode::FAILURE))
}

fn run() -> ExitCode {
    match try_run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("urdr-compare-qt3: {e}");
            ExitCode::FAILURE
        }
    }
}

fn try_run() -> Result<(), String> {
    let args = parse_args()?;
    let catalog = Catalog::load(&args.suite).map_err(|e| {
        format!("cannot load QT3 catalog: {e}\nrun scripts/fetch-testdata.sh first")
    })?;
    let seed = match args.selection {
        Selection::All => None,
        _ => Some(seed_from_env()?),
    };
    let mut processor = RemoteProcessor::new(engine(&args)?);
    let mut options = RunOptions::new(args.spec);
    options.set_prefixes = args.sets.clone();
    options.budget = Some(args.budget);
    options.cases = select(&catalog, args.selection, seed.as_deref())?;
    let detail = if args.selection == Selection::Holdout {
        Detail::CountsOnly
    } else {
        Detail::Full
    };
    let results = run_catalog(&catalog, &options, &mut processor);
    let info = RunInfo {
        processor: processor.name(),
        spec: args.spec.to_string(),
        qt3_commit: QT3_COMMIT.to_owned(),
        selection: args.selection.to_string(),
        // The server under test decides how many threads a query uses.
        cores: None,
    };
    let t = write_reports(&args.out, &info, &results, detail)
        .map_err(|e| format!("cannot write report: {e}"))?;
    // Tests the harness could not set up, per test set.
    let mut gaps: BTreeMap<&str, usize> = BTreeMap::new();
    for set in &results {
        let n = set
            .cases
            .iter()
            .filter(|c| matches!(&c.outcome, Outcome::Fail(why) if why.contains(HARNESS_GAP)))
            .count();
        if n > 0 {
            gaps.insert(&set.name, n);
        }
    }
    let total_gaps: usize = gaps.values().sum();
    std::fs::write(
        args.out.join("gaps.json"),
        serde_json::to_vec_pretty(&json!({
            "processor": info.processor,
            "spec": info.spec,
            "total": total_gaps,
            "test_sets": gaps,
        }))
        .map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("cannot write gaps.json: {e}"))?;
    println!(
        "{}, {}: {} test cases: {} pass, {} fail ({} the harness could not set up), {} error, {} n/a ({:.1}% of applicable). Report: {}",
        info.processor,
        info.spec,
        t.total(),
        t.pass,
        t.fail,
        total_gaps,
        t.error,
        t.not_applicable,
        t.pass_rate(),
        args.out.join("index.html").display()
    );
    Ok(())
}
