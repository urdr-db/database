//! Runs the W3C XSLT 3.0 test suite and writes reports.
//!
//! ```text
//! urdr-xslt30 [--out DIR] [--suite DIR] [--set PREFIX]... [--case NAME]... [--select WHICH] [--budget SECS] [--cores N] [--stub]
//! ```
//!
//! Tests run on `urdr-xslt` ([`UrdrXsltProcessor`]). Until the template
//! engine exists (X-02) it only compiles stylesheets, so only tests that
//! expect a static error can pass. `--stub` uses the stub processor, which
//! fails every applicable test.
//!
//! The transformation of a test may use as many threads as one sent to a
//! server may when nobody set a number: the machine's cores, at most
//! four. `--cores N` sets another number, and `--cores 0` runs every
//! test as it ran before a loop could use several threads. The reports
//! name the number.
//!
//! The run stops after `--budget` seconds (15 minutes by default): cases
//! not run by then count as errors. Cases that take more than two seconds
//! are named on stderr, except in a holdout run, whose case names stay
//! secret.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use urdr_qt3_runner::holdout::seed_from_env;
use urdr_qt3_runner::xslt::{
    UrdrXsltProcessor, XSLT30_COMMIT, XsltCatalog, XsltProcessor, XsltRunOptions,
    XsltStubProcessor, run_xslt_catalog, select_xslt, xslt30_dir,
};
use urdr_qt3_runner::{Cores, Detail, RunInfo, Selection, write_suite_reports};

const USAGE: &str = "usage: urdr-xslt30 [--out DIR] [--suite DIR] [--set PREFIX]... [--case NAME]... [--select all|visible|holdout] [--budget SECS] [--cores N] [--stub]";

struct Args {
    out: PathBuf,
    suite: PathBuf,
    sets: Vec<String>,
    cases: Vec<String>,
    selection: Selection,
    budget: Duration,
    cores: Cores,
    stub: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        out: PathBuf::from("target/xslt30-report"),
        suite: xslt30_dir(),
        sets: Vec::new(),
        cases: Vec::new(),
        selection: Selection::All,
        budget: Duration::from_secs(15 * 60),
        cores: Cores::engine_default(),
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
            "--case" => args.cases.push(value()?),
            "--select" => args.selection = value()?.parse()?,
            "--budget" => {
                let secs: u64 = value()?
                    .parse()
                    .map_err(|_| "--budget takes a number of seconds".to_owned())?;
                args.budget = Duration::from_secs(secs);
            }
            "--cores" => args.cores = Cores::from_arg(&value()?)?,
            "--stub" => args.stub = true,
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    Ok(args)
}

fn main() -> ExitCode {
    // Deeply nested stylesheets recurse deeply in the compiler and evaluator. The stack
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
    let catalog = match XsltCatalog::load(&args.suite) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("cannot load XSLT 3.0 catalog: {e}\nrun scripts/fetch-xslt30.sh first");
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
    let mut processor: Box<dyn XsltProcessor> = if args.stub {
        Box::new(XsltStubProcessor)
    } else {
        Box::new(UrdrXsltProcessor::new().with_cores(args.cores))
    };
    let mut options = XsltRunOptions {
        set_prefixes: args.sets,
        budget: Some(args.budget),
        ..XsltRunOptions::default()
    };
    if args.selection != Selection::Holdout {
        options.report_slow = Some(Duration::from_secs(2));
    }
    options.cases = match select_xslt(&catalog, args.selection, seed.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    // `--case` narrows the run to the named test cases, within the selection.
    if !args.cases.is_empty() {
        let named: BTreeSet<String> = args.cases.iter().cloned().collect();
        options.cases = Some(match options.cases.take() {
            Some(selected) => selected.intersection(&named).cloned().collect(),
            None => named,
        });
    }
    let detail = if args.selection == Selection::Holdout {
        Detail::CountsOnly
    } else {
        Detail::Full
    };
    let results = run_xslt_catalog(&catalog, &options, processor.as_mut());
    let info = RunInfo {
        processor: processor.name(),
        spec: "XSLT30".to_owned(),
        qt3_commit: XSLT30_COMMIT.to_owned(),
        selection: args.selection.to_string(),
        // The stub runs nothing.
        cores: (!args.stub).then(|| args.cores.to_string()),
    };
    match write_suite_reports(&args.out, "XSLT 3.0", &info, &results, detail) {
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
