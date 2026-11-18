//! P0-10 acceptance: every applicable QT3 query parses, or fails with an error
//! code the test expects; tests that expect only `XPST0003` must fail to parse.
//!
//! See `qt3_tokenize.rs` for where the suite is read from.

mod common;

use common::{qt3_dir, read_test_set, test_set_files};
use urdr_xq_syntax::{ParseOptions, parse, print_module};

/// The tree's debug form with every span (`start..end`) removed.
fn without_spans(debug: &str) -> String {
    let bytes = debug.as_bytes();
    let mut out = String::with_capacity(debug.len());
    let mut i = 0;
    while i < bytes.len() {
        let digits = |mut j: usize| {
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            j
        };
        let start_is_boundary = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if start_is_boundary && bytes[i].is_ascii_digit() {
            let j = digits(i);
            if bytes.get(j..j + 2) == Some(b"..") {
                let k = digits(j + 2);
                if k > j + 2 {
                    i = k;
                    continue;
                }
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

#[test]
fn every_qt3_query_parses_or_fails_as_expected() {
    // Deeply nested test queries need more stack than a test thread has in
    // debug builds.
    let worker = std::thread::Builder::new()
        .stack_size(512 * 1024 * 1024)
        .spawn(run);
    match worker.map(|h| h.join()) {
        Ok(Ok(())) => {}
        Ok(Err(panic)) => std::panic::resume_unwind(panic),
        Err(e) => panic!("cannot spawn test thread: {e}"),
    }
}

fn run() {
    let Some(root) = qt3_dir() else {
        eprintln!("QT3 suite not found; set URDR_QT3_DIR or run scripts/fetch-testdata.sh");
        return;
    };
    let mut total = 0usize;
    let mut wrong_error = Vec::new();
    let mut should_fail = Vec::new();
    let mut round_trip = Vec::new();
    for file in test_set_files(&root) {
        for case in read_test_set(&file) {
            total += 1;
            let options = ParseOptions {
                language: case.language,
                ..ParseOptions::default()
            };
            match parse(&case.query, options) {
                Err(e) if !case.expected_errors.iter().any(|c| c == e.code()) => {
                    wrong_error.push(format!("{}: {e}", case.name));
                }
                Ok(module)
                    if !(case.only_errors
                        && case.expected_errors.iter().all(|c| c == "XPST0003")) =>
                {
                    let printed = print_module(&module, case.language);
                    match parse(&printed, options) {
                        Ok(again) => {
                            if without_spans(&format!("{again:?}"))
                                != without_spans(&format!("{module:?}"))
                            {
                                round_trip.push(format!("{}: changed\n{printed}", case.name));
                            }
                        }
                        Err(e) => round_trip.push(format!("{}: {e}\n{printed}", case.name)),
                    }
                }
                Ok(_)
                    if case.only_errors && case.expected_errors.iter().all(|c| c == "XPST0003") =>
                {
                    should_fail.push(case.name.clone());
                }
                _ => {}
            }
        }
    }
    eprintln!(
        "parsed {total} QT3 queries: {} failed with an unexpected error, {} parsed but expect XPST0003, {} failed the round trip",
        wrong_error.len(),
        should_fail.len(),
        round_trip.len()
    );
    assert!(total > 20_000, "only {total} test cases found");
    assert!(
        wrong_error.is_empty() && should_fail.is_empty() && round_trip.is_empty(),
        "unexpected errors:\n{}\n\nshould not parse:\n{}\n\nround trip:\n{}",
        wrong_error
            .iter()
            .take(80)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n"),
        should_fail
            .iter()
            .take(80)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n"),
        round_trip
            .iter()
            .take(15)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n"),
    );
}
