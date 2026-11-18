//! Runs the QT3 suite and writes reports.
//!
//! ```text
//! urdr-qt3 [--spec XQ31] [--out DIR] [--suite DIR] [--set PREFIX]...
//! ```
//!
//! Only the stub processor exists until the query engine does.

use std::path::PathBuf;
use std::process::ExitCode;

use urdr_qt3_runner::holdout::seed_from_env;
use urdr_qt3_runner::{
    Catalog, Detail, Processor, QT3_COMMIT, RunInfo, RunOptions, Selection, Spec, StubProcessor,
    qt3_dir, run_catalog, select, write_reports,
};

const USAGE: &str =
    "usage: urdr-qt3 [--spec XQ31|XP31|...] [--out DIR] [--suite DIR] [--set PREFIX]...";

struct Args {
    spec: Spec,
    out: PathBuf,
    suite: PathBuf,
    sets: Vec<String>,
    selection: Selection,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        spec: Spec::XQ31,
        out: PathBuf::from("target/qt3-report"),
        suite: qt3_dir(),
        sets: Vec::new(),
        selection: Selection::All,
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
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    Ok(args)
}

fn main() -> ExitCode {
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
    let mut processor = StubProcessor;
    let mut options = RunOptions::new(args.spec);
    options.set_prefixes = args.sets;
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
    let results = run_catalog(&catalog, &options, &mut processor);
    let info = RunInfo {
        processor: processor.name(),
        spec: args.spec.to_string(),
        qt3_commit: QT3_COMMIT.to_owned(),
        selection: args.selection.to_string(),
    };
    match write_reports(&args.out, &info, &results, detail) {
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
