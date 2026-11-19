//! Runs the dictionary and TEI query lists on Urdr and on BaseX and/or
//! eXist-db, and reports every answer that differs.
//!
//! ```text
//! urdr-difftest [--basex <basex.jar>] [--exist <http://host:port>]
//!               [--exist-user <user>] [--exist-password <password>]
//!               [--generated <n>] [--only <text>] [--work <dir>]
//!               [--json <file>] [--timeout-ms <ms>]
//! ```
//!
//! At least one of `--basex` and `--exist` is needed. Exit status: 0 when
//! no answer points at an Urdr bug, 1 when one does, 2 when a processor
//! could not run. See `docs/testing/difftest.md`.

use std::path::PathBuf;
use std::process::ExitCode;

use urdr_bench::Corpus;
use urdr_difftest::basex::BaseX;
use urdr_difftest::exist::Exist;
use urdr_difftest::report::{Row, classify};
use urdr_difftest::urdr::Urdr;
use urdr_difftest::{Doc, Job, Processor, ProcessorError, Query, queries, report};

const USAGE: &str = "usage: urdr-difftest [--basex <basex.jar>] [--exist <http://host:port>] \
[--exist-user <user>] [--exist-password <password>] [--generated <n>] [--only <text>] \
[--work <dir>] [--json <file>] [--timeout-ms <ms>]";

#[derive(Debug)]
struct Options {
    basex: Option<PathBuf>,
    exist: Option<String>,
    exist_user: String,
    exist_password: String,
    generated: u64,
    only: Option<String>,
    work: PathBuf,
    json: Option<PathBuf>,
    timeout_ms: u32,
}

fn options(args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        basex: None,
        exist: None,
        exist_user: "admin".to_owned(),
        exist_password: String::new(),
        generated: 2,
        only: None,
        work: PathBuf::from("target/difftest"),
        json: None,
        timeout_ms: 30_000,
    };
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag.as_str() {
            "--basex" => o.basex = Some(value()?.into()),
            "--exist" => o.exist = Some(value()?),
            "--exist-user" => o.exist_user = value()?,
            "--exist-password" => o.exist_password = value()?,
            "--generated" => o.generated = value()?.parse().map_err(|_| "bad --generated")?,
            "--only" => o.only = Some(value()?),
            "--work" => o.work = value()?.into(),
            "--json" => o.json = Some(value()?.into()),
            "--timeout-ms" => o.timeout_ms = value()?.parse().map_err(|_| "bad --timeout-ms")?,
            _ => return Err(USAGE.to_owned()),
        }
    }
    if o.basex.is_none() && o.exist.is_none() {
        return Err(format!("give --basex, --exist or both\n{USAGE}"));
    }
    Ok(o)
}

/// The fixture plus `n` generated files of one corpus.
fn corpus_docs(corpus: Corpus, fixture_name: &str, n: u64) -> Vec<Doc> {
    let mut docs = vec![Doc {
        name: fixture_name.to_owned(),
        data: corpus.fixture().as_bytes().to_vec(),
    }];
    let mut left = n;
    if left > 0 {
        // Generate without a size limit and stop the sink after `n` files.
        let mut files = Vec::new();
        corpus
            .generate(u64::MAX, corpus.default_seed(), |name, data| {
                files.push(Doc {
                    name: name.to_owned(),
                    data: data.to_vec(),
                });
                left -= 1;
                if left == 0 {
                    Err(std::io::Error::other("enough"))
                } else {
                    Ok(())
                }
            })
            .ok();
        docs.extend(files);
    }
    docs
}

fn run(o: &Options) -> Result<Vec<Row>, ProcessorError> {
    let wanted = |q: &Query| o.only.as_ref().is_none_or(|t| q.name.contains(t.as_str()));
    let sets: Vec<(&str, Vec<Doc>, Vec<Query>)> = vec![
        (
            "dict",
            corpus_docs(Corpus::Dictionary, "haller1_0001-0017.xml", o.generated),
            queries::parse(queries::DICTIONARY),
        ),
        (
            "tei",
            corpus_docs(Corpus::Tei, "Sermo_de_die_iudicii.xml", o.generated),
            queries::parse(queries::TEI),
        ),
    ];
    let docs: Vec<Doc> = sets.iter().flat_map(|(_, d, _)| d.clone()).collect();
    let mut jobs: Vec<(&str, Job<'_>)> = Vec::new();
    let mut offset = 0;
    for (corpus, ds, qs) in &sets {
        for d in 0..ds.len() {
            for q in qs.iter().filter(|q| wanted(q)) {
                jobs.push((
                    corpus,
                    Job {
                        doc: offset + d,
                        query: q,
                    },
                ));
            }
        }
        offset += ds.len();
    }
    let plain: Vec<Job<'_>> = jobs.iter().map(|(_, j)| *j).collect();
    eprintln!(
        "{} documents, {} query runs per processor",
        docs.len(),
        plain.len()
    );

    let mut refs: Vec<Box<dyn Processor>> = Vec::new();
    if let Some(jar) = &o.basex {
        refs.push(Box::new(BaseX::new(jar.clone(), o.work.join("basex"))));
    }
    if let Some(url) = &o.exist {
        refs.push(Box::new(Exist::new(url, &o.exist_user, &o.exist_password)?));
    }
    let mut urdr = Urdr::new(o.work.join("urdr"), o.timeout_ms);
    eprintln!("running Urdr");
    let urdr_out = urdr.run(&docs, &plain)?;
    let mut ref_out = Vec::new();
    for r in &mut refs {
        eprintln!("running {}", r.name());
        ref_out.push((r.name(), r.run(&docs, &plain)?));
    }
    Ok(jobs
        .iter()
        .enumerate()
        .map(|(i, (corpus, job))| {
            let refs: Vec<_> = ref_out
                .iter()
                .map(|(name, out)| (name.clone(), out[i].clone()))
                .collect();
            let outcomes: Vec<_> = refs.iter().map(|(_, o)| o.clone()).collect();
            Row {
                corpus: (*corpus).to_owned(),
                query: job.query.name.clone(),
                doc: docs[job.doc].name.clone(),
                verdict: classify(&urdr_out[i], &outcomes),
                urdr: urdr_out[i].clone(),
                refs,
            }
        })
        .collect())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let o = match options(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let rows = match run(&o) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    print!("{}", report::text(&rows));
    if let Some(path) = &o.json {
        let text = serde_json::to_string_pretty(&report::json(&rows)).unwrap_or_default();
        if let Err(e) = std::fs::write(path, text) {
            eprintln!("cannot write {}: {e}", path.display());
            return ExitCode::from(2);
        }
    }
    if rows.iter().any(|r| r.verdict.is_bug()) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
