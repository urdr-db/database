//! `urdr-evalbench` runs every case: a change to the evaluator, the
//! planner or the XSLT compiler that breaks one of its queries or
//! stylesheets is found here and not when someone next measures
//! (performance review of 25 Nov 2026, finding Q4).

#![allow(clippy::unwrap_used)] // Tests may unwrap.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_urdr-evalbench");

const CASES: [&str; 14] = [
    "loop",
    "builtin",
    "call",
    "recursion",
    "guarded",
    "paths",
    "construct",
    "construct-into",
    "construct-call",
    "walk",
    "predicate",
    "compare",
    "xslt-copy",
    "xslt-templates",
];

fn run(args: &[&str]) -> String {
    let work = tempfile::tempdir().unwrap();
    let out = Command::new(BIN)
        .arg(work.path())
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn lists_its_cases() {
    let listed = run(&["--list"]);
    assert_eq!(listed.lines().collect::<Vec<_>>(), CASES);
}

#[test]
fn every_case_runs_at_a_small_scale() {
    let table = run(&["--scale", "0.01", "--runs", "1"]);
    for case in CASES {
        let row = table
            .lines()
            .find(|l| l.starts_with(&format!("| `{case}` |")))
            .unwrap_or_else(|| panic!("no row for {case} in\n{table}"));
        let cells: Vec<&str> = row.split('|').map(str::trim).collect();
        let items: usize = cells[3].parse().unwrap();
        let ns: f64 = cells[4].parse().unwrap();
        assert!(items >= 1000, "{row}");
        assert!(ns > 0.0, "{row}");
    }
}

#[test]
fn the_old_way_runs_the_query_cases_too() {
    for case in ["call", "recursion", "guarded", "paths", "construct-call"] {
        let new = run(&["--scale", "0.01", "--case", case, "--untimed", "1"]);
        let old = run(&["--scale", "0.01", "--case", case, "--untimed", "1", "--old"]);
        assert_eq!(new, old, "{case}");
    }
}

#[test]
fn untimed_runs_print_the_items_of_each_case() {
    for n in ["0", "1", "2"] {
        let line = run(&["--scale", "0.01", "--case", "loop", "--untimed", n]);
        assert_eq!(line.trim(), "loop 10000");
    }
    let lines = run(&["--scale", "0.01", "--untimed", "1"]);
    let names: Vec<&str> = lines.lines().filter_map(|l| l.split(' ').next()).collect();
    assert_eq!(names, CASES);
}
