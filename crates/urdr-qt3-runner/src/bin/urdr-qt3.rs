//! Runs the QT3 suite and writes reports.
//!
//! ```text
//! urdr-qt3 [--spec XQ31] [--out DIR] [--suite DIR] [--set PREFIX]... [--select WHICH] [--budget SECS] [--cores N] [--exact-spec] [--stub]
//! ```
//!
//! A test written only for earlier versions of the language (`XQ10` or
//! `XQ30` in an `XQ31` run) runs in the newest of them it applies to;
//! `--exact-spec` counts such tests as not applicable instead.
//!
//! Tests run on the Urdr query engine ([`UrdrProcessor`]); `--stub` uses
//! the stub processor instead, which fails every applicable test.
//!
//! The query of a test may use as many threads as one sent to a
//! server may when nobody set a number: the machine's cores, at most
//! four. `--cores N` sets another number, and `--cores 0` runs every
//! test as it ran before a loop could use several threads. The reports
//! name the number.
//!
//! The run stops after `--budget` seconds (15 minutes by default): cases
//! not run by then count as errors. Cases that take more than two seconds
//! are named on stderr, except in a holdout run, whose case names stay
//! secret.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use urdr_qt3_runner::holdout::seed_from_env;
use urdr_qt3_runner::{
    Catalog, Cores, Detail, Processor, QT3_COMMIT, RunInfo, RunOptions, Selection, Spec,
    StubProcessor, UrdrProcessor, qt3_dir, run_catalog, select, write_reports,
};

const USAGE: &str = "usage: urdr-qt3 [--spec XQ31|XP31|...] [--out DIR] [--suite DIR] [--set PREFIX]... [--select all|visible|holdout] [--budget SECS] [--cores N] [--exact-spec] [--stub]";

struct Args {
    spec: Spec,
    out: PathBuf,
    suite: PathBuf,
    sets: Vec<String>,
    selection: Selection,
    budget: Duration,
    cores: Cores,
    exact_spec: bool,
    stub: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        spec: Spec::XQ31,
        out: PathBuf::from("target/qt3-report"),
        suite: qt3_dir(),
        sets: Vec::new(),
        selection: Selection::All,
        budget: Duration::from_secs(15 * 60),
        cores: Cores::engine_default(),
        exact_spec: false,
        stub: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| format!("{a} needs a value\n{USAGE}"))
        };
        match a.as_str() {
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
            "--cores" => args.cores = Cores::from_arg(&value()?)?,
            "--exact-spec" => args.exact_spec = true,
            "--stub" => args.stub = true,
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    Ok(args)
}

fn main() -> ExitCode {
    // Deeply nested queries recurse deeply in the analyzer and evaluator. The stack
    // must hold `CALL_DEPTH` levels of recursion (see `urdr::CALL_DEPTH`).
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(run)
        .map_or(ExitCode::FAILURE, |t| t.join().unwrap_or(ExitCode::FAILURE))
}

fn run() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let catalog = match Catalog::load(&args.suite) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot load QT3 catalog: {e}\nrun scripts/fetch-testdata.sh first");
            return ExitCode::FAILURE;
        }
    };
    let seed = match args.selection {
        Selection::All => None,
        _ => match seed_from_env() {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::FAILURE;
            }
        },
    };
    let mut processor: Box<dyn Processor> = if args.stub {
        Box::new(StubProcessor)
    } else {
        Box::new(UrdrProcessor::new().with_cores(args.cores))
    };
    let mut options = RunOptions::new(args.spec);
    options.set_prefixes = args.sets;
    options.budget = Some(args.budget);
    options.older = !args.exact_spec;
    if args.selection != Selection::Holdout {
        options.report_slow = Some(Duration::from_secs(2));
    }
    options.cases = match select(&catalog, args.selection, seed.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let detail = if args.selection == Selection::Holdout {
        Detail::CountsOnly
    } else {
        Detail::Full
    };
    let results = run_catalog(&catalog, &options, processor.as_mut());
    let info = RunInfo {
        processor: processor.name(),
        spec: args.spec.to_string(),
        qt3_commit: QT3_COMMIT.to_owned(),
        selection: args.selection.to_string(),
        // The stub runs nothing.
        cores: (!args.stub).then(|| args.cores.to_string()),
    };
    match write_reports(&args.out, &info, &results, detail) {
        Ok(t) => {
            println!(
                "{} test cases: {} pass, {} fail, {} error, {} n/a ({:.1}% of applicable; {} run in an earlier version). Report: {}",
                t.total(),
                t.pass,
                t.fail,
                t.error,
                t.not_applicable,
                t.pass_rate(),
                t.older,
                args.out.join("index.html").display()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cannot write report: {e}");
            ExitCode::FAILURE
        }
    }
}
