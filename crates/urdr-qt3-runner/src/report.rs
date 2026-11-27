//! JSON and HTML reports, one pair per test set plus an index.

use std::fmt::Write as _;
use std::path::Path;

use serde::Serialize;

use crate::run::{Outcome, SetResult};

/// Outcome counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    /// Passed.
    pub pass: usize,
    /// Failed.
    pub fail: usize,
    /// Harness or processor error.
    pub error: usize,
    /// Not applicable.
    pub not_applicable: usize,
    /// Of the applicable cases, those written only for earlier versions of
    /// the language and run in one of them.
    pub older: usize,
}

impl Counts {
    /// Counts the outcomes of one test set.
    #[must_use]
    pub fn of(set: &SetResult) -> Counts {
        let mut c = Counts::default();
        for case in &set.cases {
            if case.spec.is_some() && !matches!(case.outcome, Outcome::NotApplicable(_)) {
                c.older += 1;
            }
            match case.outcome {
                Outcome::Pass => c.pass += 1,
                Outcome::Fail(_) => c.fail += 1,
                Outcome::Error(_) => c.error += 1,
                Outcome::NotApplicable(_) => c.not_applicable += 1,
            }
        }
        c
    }

    /// Total test cases.
    #[must_use]
    pub fn total(&self) -> usize {
        self.pass + self.fail + self.error + self.not_applicable
    }

    /// Pass rate over applicable tests, in percent.
    #[must_use]
    pub fn pass_rate(&self) -> f64 {
        let applicable = self.pass + self.fail + self.error;
        if applicable == 0 {
            0.0
        } else {
            100.0 * self.pass as f64 / applicable as f64
        }
    }

    fn add(&mut self, o: Counts) {
        self.pass += o.pass;
        self.fail += o.fail;
        self.error += o.error;
        self.not_applicable += o.not_applicable;
        self.older += o.older;
    }
}

/// How much a report shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    /// Every test case with its outcome and reason.
    Full,
    /// Counts per test set only. Used for the holdout, so its membership
    /// is not published.
    CountsOnly,
}

/// Facts about the run shown at the top of every report.
#[derive(Debug, Clone, Serialize)]
pub struct RunInfo {
    /// Processor name.
    pub processor: String,
    /// Spec under test.
    pub spec: String,
    /// Commit of the test suite (QT3, or the suite named in
    /// [`write_suite_reports`]).
    pub qt3_commit: String,
    /// Which tests: `all`, `visible` or `holdout`.
    pub selection: String,
    /// The threads a test's query or transformation could use
    /// ([`crate::Cores`]): `off` or the number. `None` where the runner
    /// does not decide it: a stub, or a server asked over the network.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cores: Option<String>,
}

#[derive(Serialize)]
struct SetReport<'a> {
    run: &'a RunInfo,
    test_set: &'a str,
    counts: Counts,
    #[serde(skip_serializing_if = "Option::is_none")]
    cases: Option<&'a [crate::run::CaseResult]>,
}

#[derive(Serialize)]
struct IndexEntry<'a> {
    test_set: &'a str,
    counts: Counts,
}

#[derive(Serialize)]
struct Index<'a> {
    run: &'a RunInfo,
    totals: Counts,
    test_sets: Vec<IndexEntry<'a>>,
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

const STYLE: &str = "body{font:14px system-ui,sans-serif;margin:2em;color:#222}\
table{border-collapse:collapse}td,th{border:1px solid #ccc;padding:3px 8px;text-align:left;vertical-align:top}\
.pass{color:#16794a}.fail{color:#b3261e}.error{color:#8a5a00}.na{color:#777}";

fn header(out: &mut String, suite: &str, title: &str, run: &RunInfo) {
    let _ = write!(
        out,
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{t}</title><style>{STYLE}</style></head><body>\
<h1>{t}</h1><p>Processor: {p} · Spec: {s} · Tests: {sel}{cores} · {suite} commit <code>{c}</code></p>",
        suite = esc(suite),
        t = esc(title),
        p = esc(&run.processor),
        s = esc(&run.spec),
        sel = esc(&run.selection),
        cores = run
            .cores
            .as_ref()
            .map(|n| format!(" · Cores: {}", esc(n)))
            .unwrap_or_default(),
        c = esc(&run.qt3_commit),
    );
}

fn counts_row(c: Counts) -> String {
    format!(
        "<td class=pass>{}</td><td class=fail>{}</td><td class=error>{}</td><td class=na>{}</td><td>{}</td><td>{:.1}%</td>",
        c.pass,
        c.fail,
        c.error,
        c.not_applicable,
        c.total(),
        c.pass_rate()
    )
}

const COUNT_HEADS: &str =
    "<th>Pass</th><th>Fail</th><th>Error</th><th>N/A</th><th>Total</th><th>Pass rate</th>";

fn set_html(suite: &str, run: &RunInfo, set: &SetResult, counts: Counts, detail: Detail) -> String {
    let mut out = String::new();
    header(&mut out, suite, &format!("{suite} · {}", set.name), run);
    let _ = write!(
        out,
        "<p><a href=\"index.html\">All test sets</a></p><table><tr>{COUNT_HEADS}</tr><tr>{}</tr></table><h2>Test cases</h2><table><tr><th>Test case</th><th>Outcome</th><th>Reason</th></tr>",
        counts_row(counts)
    );
    if detail == Detail::CountsOnly {
        out.push_str(
            "</table><p>Test cases are not listed for this selection.</p></body></html>\n",
        );
        return out;
    }
    for case in &set.cases {
        let (class, reason) = match &case.outcome {
            Outcome::Pass => ("pass", ""),
            Outcome::Fail(r) => ("fail", r.as_str()),
            Outcome::Error(r) => ("error", r.as_str()),
            Outcome::NotApplicable(r) => ("na", r.as_str()),
        };
        let version = case.spec.map(|s| format!(" ({s})")).unwrap_or_default();
        let _ = write!(
            out,
            "<tr><td>{}{}</td><td class={class}>{}</td><td>{}</td></tr>",
            esc(&case.name),
            esc(&version),
            case.outcome.label(),
            esc(reason)
        );
    }
    out.push_str("</table></body></html>\n");
    out
}

/// Keeps file names portable: test-set names are already safe, but be sure.
fn file_stem(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Writes `<set>.json` and `<set>.html` for every test set, and
/// `index.json` and `index.html` with totals, into `dir`. With
/// [`Detail::CountsOnly`] no test-case names or reasons are written.
///
/// # Errors
/// I/O or serialisation errors.
pub fn write_reports(
    dir: &Path,
    run: &RunInfo,
    sets: &[SetResult],
    detail: Detail,
) -> std::io::Result<Counts> {
    write_suite_reports(dir, "QT3", run, sets, detail)
}

/// [`write_reports`] for another suite: `suite` names it in titles, for
/// example `XSLT 3.0`. [`RunInfo::qt3_commit`] holds that suite's commit.
///
/// # Errors
/// I/O or serialisation errors.
pub fn write_suite_reports(
    dir: &Path,
    suite: &str,
    run: &RunInfo,
    sets: &[SetResult],
    detail: Detail,
) -> std::io::Result<Counts> {
    std::fs::create_dir_all(dir)?;
    let mut totals = Counts::default();
    let mut entries = Vec::new();
    for set in sets {
        let counts = Counts::of(set);
        totals.add(counts);
        let stem = file_stem(&set.name);
        let report = SetReport {
            run,
            test_set: &set.name,
            counts,
            cases: (detail == Detail::Full).then_some(set.cases.as_slice()),
        };
        let json = serde_json::to_string_pretty(&report).map_err(std::io::Error::other)?;
        std::fs::write(dir.join(format!("{stem}.json")), json)?;
        std::fs::write(
            dir.join(format!("{stem}.html")),
            set_html(suite, run, set, counts, detail),
        )?;
        entries.push(IndexEntry {
            test_set: &set.name,
            counts,
        });
    }

    let mut html = String::new();
    header(
        &mut html,
        suite,
        &format!("{suite} conformance report"),
        run,
    );
    if totals.older > 0 {
        let _ = write!(
            html,
            "<p>{} of the applicable test cases are written only for earlier versions of the language; each ran in the newest of those versions it is written for, which its test set report names.</p>",
            totals.older
        );
    }
    let _ = write!(
        html,
        "<table><tr><th>Test set</th>{COUNT_HEADS}</tr><tr><th>All</th>{}</tr>",
        counts_row(totals)
    );
    for e in &entries {
        let _ = write!(
            html,
            "<tr><td><a href=\"{}.html\">{}</a></td>{}</tr>",
            esc(&file_stem(e.test_set)),
            esc(e.test_set),
            counts_row(e.counts)
        );
    }
    html.push_str("</table></body></html>\n");
    std::fs::write(dir.join("index.html"), html)?;

    let index = Index {
        run,
        totals,
        test_sets: entries,
    };
    let json = serde_json::to_string_pretty(&index).map_err(std::io::Error::other)?;
    std::fs::write(dir.join("index.json"), json)?;
    Ok(totals)
}
