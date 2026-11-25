//! Runs the XQuery and XPath Full Text Test Suite (XQFTTS) and writes
//! reports.
//!
//! ```text
//! urdr-xqftts [--out DIR] [--suite DIR] [--set PREFIX]... [--select WHICH] [--budget SECS] [--stub]
//! ```
//!
//! Tests run on the engine ([`UrdrXqfttsProcessor`]), on in-memory
//! documents. `--set` selects test groups by the start of their name
//! (`MinimalConformance / Examples`). An error by which a processor
//! says it lacks an optional feature never passes a test.
//! `--stub` uses the stub processor, which fails every test.
//!
//! The run stops after `--budget` seconds (15 minutes by default): cases
//! not run by then count as errors. Cases that take more than two seconds
//! are named on stderr, except in a holdout run, whose case names stay
//! secret.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use urdr_qt3_runner::holdout::seed_from_env;
use urdr_qt3_runner::xqftts::{
    UrdrXqfttsProcessor, XQFTTS_COMMIT, XqfttsCatalog, XqfttsProcessor, XqfttsRunOptions,
    XqfttsStubProcessor, run_xqftts_catalog, select_xqftts, xqftts_dir,
};
use urdr_qt3_runner::{Detail, RunInfo, Selection, write_suite_reports};

const USAGE: &str = "usage: urdr-xqftts [--out DIR] [--suite DIR] [--set PREFIX]... [--select all|visible|holdout] [--budget SECS] [--stub]";

struct Args {
    out: PathBuf,
    suite: PathBuf,
    sets: Vec<String>,
    selection: Selection,
    budget: Duration,
    stub: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        out: PathBuf::from("target/xqftts-report"),
        suite: xqftts_dir(),
        sets: Vec::new(),
        selection: Selection::All,
        budget: Duration::from_secs(15 * 60),
        stub: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| format!("{a} needs a value\n{USAGE}"))
        };
        match a.as_str() {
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
            "--stub" => args.stub = true,
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    Ok(args)
}

fn main() -> ExitCode {
    // Deeply nested queries recurse deeply in the compiler and evaluator. The stack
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
    let catalog = match XqfttsCatalog::load(&args.suite) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot load XQFTTS catalog: {e}\nrun scripts/fetch-xqftts.sh first");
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
    let mut processor: Box<dyn XqfttsProcessor> = if args.stub {
        Box::new(XqfttsStubProcessor)
    } else {
        Box::new(UrdrXqfttsProcessor::new())
    };
    let mut options = XqfttsRunOptions {
        group_prefixes: args.sets,
        budget: Some(args.budget),
        ..XqfttsRunOptions::default()
    };
    if args.selection != Selection::Holdout {
        options.report_slow = Some(Duration::from_secs(2));
    }
    options.cases = match select_xqftts(&catalog, args.selection, seed.as_deref()) {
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
    let results = run_xqftts_catalog(&catalog, &options, processor.as_mut());
    let info = RunInfo {
        processor: processor.name(),
        spec: "XQFT10".to_owned(),
        qt3_commit: XQFTTS_COMMIT.to_owned(),
        selection: args.selection.to_string(),
    };
    match write_suite_reports(&args.out, "XQFTTS", &info, &results, detail) {
        Ok(t) => {
            println!(
                "{} test cases: {} pass, {} fail, {} error, {} n/a ({:.1}% of applicable). Report: {}",
                t.total(),
                t.pass,
                t.fail,
                t.error,
                t.not_applicable,
                t.pass_rate(),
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
