//! Writes an XMark-shaped document: `urdr-xmark <scale> [<file>]`.
//! Without a file the document goes to standard output.

use std::io::{BufWriter, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(scale) = args.next().and_then(|s| s.parse::<f64>().ok()) else {
        eprintln!("usage: urdr-xmark <scale> [<file>]");
        return ExitCode::FAILURE;
    };
    let out: Box<dyn Write> = match args.next() {
        Some(path) => match std::fs::File::create(&path) {
            Ok(f) => Box::new(f),
            Err(e) => {
                eprintln!("cannot create {path}: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => Box::new(std::io::stdout().lock()),
    };
    match urdr_bench::xmark::generate(scale, urdr_bench::xmark::DEFAULT_SEED, BufWriter::new(out)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cannot write document: {e}");
            ExitCode::FAILURE
        }
    }
}
