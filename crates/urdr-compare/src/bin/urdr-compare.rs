//! Compares Urdr with eXist-db and BaseX on the dictionary workload: load
//! time, size on disk and lookup latency over each server's network
//! interface. See `docs/testing/comparison.md`.
//!
//! ```text
//! urdr-compare <size> <work-dir> [--out results.json] [--samples N]
//!     [--urdr host:port --urdr-ca server.crt --urdr-data DIR]
//!     [--basex host:port --basex-data DIR]
//!     [--exist http://host:port --exist-data DIR]
//!     [--mysql host:port [--mysql-user USER]]
//! ```
//!
//! Passwords come from `URDR_PASSWORD`, `BASEX_PASSWORD` and
//! `EXIST_PASSWORD` (empty if unset); every server is logged in to as
//! `admin`. MySQL, the relational reference, is logged in to as
//! `--mysql-user` (`root` by default) with `MYSQL_PASSWORD`; its size is
//! the size of its tablespace files as the server reports it. The `--*-data` folders are the servers' data folders, read only
//! to measure their size: for Urdr its data directory, for BaseX its
//! `DBPATH`, for eXist-db its `data` folder (mounted from the container).
//! eXist-db's size is the growth of that folder during the load, so start
//! it fresh. The servers are loaded and queried one after another, so none
//! competes with another for the machine.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use serde_json::json;
use urdr_bench::{Corpus, corpus_dir};
use urdr_compare::basex::BaseX;
use urdr_compare::exist::Exist;
use urdr_compare::mysql::MySql;
use urdr_compare::stats::percentile_ms;
use urdr_compare::urdr::Urdr;
use urdr_compare::workload::{corpus_files, pick};
use urdr_compare::{Database, Error, Kind, Lookup, dir_size};

const USAGE: &str = "usage: urdr-compare <size> <work-dir> [--out results.json] [--samples N] \
[--urdr host:port --urdr-ca server.crt --urdr-data DIR] [--basex host:port --basex-data DIR] \
[--exist http://host:port --exist-data DIR] [--mysql host:port [--mysql-user USER]]";

/// The database every server stores the corpus in.
const DATABASE: &str = "dict";

#[derive(Debug, Default)]
struct Args {
    size: u64,
    size_label: String,
    work: PathBuf,
    out: Option<PathBuf>,
    samples: usize,
    urdr: Option<String>,
    urdr_ca: Option<PathBuf>,
    urdr_data: Option<PathBuf>,
    basex: Option<String>,
    basex_data: Option<PathBuf>,
    exist: Option<String>,
    exist_data: Option<PathBuf>,
    mysql: Option<String>,
    mysql_user: Option<String>,
}

fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_uppercase();
    let (num, mult) = [("GB", 1e9), ("MB", 1e6), ("KB", 1e3), ("B", 1.0)]
        .iter()
        .find_map(|(suf, m)| s.strip_suffix(suf).map(|n| (n.to_owned(), *m)))
        .unwrap_or((s.clone(), 1.0));
    let n: f64 = num.trim().parse().ok()?;
    (n > 0.0).then(|| (n * mult).round() as u64)
}

fn args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let size_label = it.next().ok_or(USAGE)?;
    let mut a = Args {
        size: parse_size(&size_label).ok_or(USAGE)?,
        size_label,
        work: PathBuf::from(it.next().ok_or(USAGE)?),
        samples: 200,
        ..Args::default()
    };
    while let Some(flag) = it.next() {
        let v = it.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--out" => a.out = Some(v.into()),
            "--samples" => a.samples = v.parse().map_err(|_| USAGE)?,
            "--urdr" => a.urdr = Some(v),
            "--urdr-ca" => a.urdr_ca = Some(v.into()),
            "--urdr-data" => a.urdr_data = Some(v.into()),
            "--basex" => a.basex = Some(v),
            "--basex-data" => a.basex_data = Some(v.into()),
            "--exist" => a.exist = Some(v),
            "--exist-data" => a.exist_data = Some(v.into()),
            "--mysql" => a.mysql = Some(v),
            "--mysql-user" => a.mysql_user = Some(v),
            _ => return Err(USAGE.into()),
        }
    }
    if a.urdr.is_none() && a.basex.is_none() && a.exist.is_none() && a.mysql.is_none() {
        return Err(format!("name at least one server\n{USAGE}"));
    }
    Ok(a)
}

/// One server under test, with where its data is measured.
struct Server {
    db: Box<dyn Database>,
    /// Folder whose size is the database's size.
    data: Option<PathBuf>,
    /// Measure the folder's growth during the load instead of its size.
    growth: bool,
}

/// What one lookup kind measured on one server.
#[derive(Debug, Default)]
struct KindResult {
    supported: bool,
    samples: Vec<Duration>,
    server: Vec<Duration>,
    bytes: usize,
    /// Results per lookup, from the `count(…)` form, in lookup order.
    counts: Vec<Option<u64>>,
    errors: usize,
    first_error: Option<String>,
}

#[derive(Debug, Default)]
struct ServerResult {
    name: &'static str,
    relational: bool,
    load: Duration,
    load_parts: Vec<(&'static str, Duration)>,
    bytes: Option<u64>,
    kinds: BTreeMap<Kind, KindResult>,
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

fn measure(server: &mut Server, corpus: &Path, lookups: &[Lookup]) -> Result<ServerResult, Error> {
    let name = server.db.name();
    let before = server.data.as_deref().map_or(0, dir_size);
    eprintln!("{name}: loading");
    let t0 = Instant::now();
    server.db.load(corpus)?;
    let load = t0.elapsed();
    eprintln!("{name}: loaded in {:.1} s", load.as_secs_f64());
    let mut out = ServerResult {
        name,
        relational: server.db.relational(),
        load,
        load_parts: server.db.load_parts(),
        ..ServerResult::default()
    };
    for kind in Kind::ALL {
        let mine: Vec<&Lookup> = lookups.iter().filter(|l| l.kind == kind).collect();
        let mut r = KindResult::default();
        let queries: Vec<Option<(String, String)>> = mine
            .iter()
            .map(|l| {
                Some((
                    server.db.query_text(l, false)?,
                    server.db.query_text(l, true)?,
                ))
            })
            .collect();
        r.supported = queries.iter().all(Option::is_some) && !queries.is_empty();
        if !r.supported {
            eprintln!("{name}: {} not supported", kind.id());
            out.kinds.insert(kind, r);
            continue;
        }
        // Results per lookup, for the agreement check (not timed); this
        // also warms the cache.
        for (l, q) in mine.iter().zip(&queries) {
            let Some((_, count)) = q else { continue };
            r.counts.push(match server.db.run(l, count) {
                Ok((text, _)) => text.trim().parse().ok(),
                Err(e) => {
                    r.errors += 1;
                    r.first_error.get_or_insert(e.0);
                    None
                }
            });
        }
        // Pass 0 warms the cache; pass 1 is measured.
        for pass in 0..2 {
            for (l, q) in mine.iter().zip(&queries) {
                let Some((query, _)) = q else { continue };
                let t = Instant::now();
                let answer = server.db.run(l, query);
                let took = t.elapsed();
                if pass == 0 {
                    continue;
                }
                match answer {
                    Ok((_, a)) => {
                        r.samples.push(took);
                        r.bytes += a.bytes;
                        if let Some(s) = a.server_time {
                            r.server.push(s);
                        }
                    }
                    Err(e) => {
                        r.errors += 1;
                        r.first_error.get_or_insert(e.0);
                    }
                }
            }
        }
        eprintln!(
            "{name}: {} p99 {:.2} ms ({} samples, {} errors)",
            kind.id(),
            percentile_ms(&r.samples, 0.99),
            r.samples.len(),
            r.errors
        );
        out.kinds.insert(kind, r);
    }
    out.bytes = match server.data.as_deref() {
        Some(d) => {
            let after = dir_size(d);
            Some(if server.growth {
                after.saturating_sub(before)
            } else {
                after
            })
        }
        None => server.db.size_bytes().transpose()?,
    };
    Ok(out)
}

/// Lookups where the servers that answer give different numbers of
/// results, per kind: the number of such lookups and a few examples.
fn disagreements(
    results: &[ServerResult],
    lookups: &[Lookup],
) -> BTreeMap<Kind, (usize, Vec<String>)> {
    let mut out = BTreeMap::new();
    for kind in Kind::ALL {
        let mine: Vec<&Lookup> = lookups.iter().filter(|l| l.kind == kind).collect();
        let answering: Vec<&ServerResult> = results
            .iter()
            .filter(|r| r.kinds.get(&kind).is_some_and(|k| k.supported))
            .collect();
        let mut n = 0;
        let mut examples = Vec::new();
        for (i, l) in mine.iter().enumerate() {
            let counts: Vec<(&str, Option<u64>)> = answering
                .iter()
                .map(|r| (r.name, r.kinds[&kind].counts.get(i).copied().flatten()))
                .collect();
            if counts.windows(2).any(|w| w[0].1 != w[1].1) {
                n += 1;
                if examples.len() < 3 {
                    let what: Vec<String> = counts
                        .iter()
                        .map(|(s, c)| {
                            format!("{s} {}", c.map_or("error".into(), |c| c.to_string()))
                        })
                        .collect();
                    examples.push(format!("{:?}: {}", l.value, what.join(", ")));
                }
            }
        }
        out.insert(kind, (n, examples));
    }
    out
}

fn run(a: &Args) -> Result<bool, String> {
    let corpus = corpus_dir(&a.work, Corpus::Dictionary, a.size).map_err(|e| e.to_string())?;
    let files = corpus_files(&corpus).map_err(|e| e.to_string())?;
    let corpus_bytes: u64 = files
        .iter()
        .filter_map(|f| f.metadata().ok())
        .map(|m| m.len())
        .sum();
    let lookups = pick(&files, a.samples).map_err(|e| e.to_string())?;
    eprintln!(
        "corpus: {} files, {:.1} MB; {} lookups",
        files.len(),
        corpus_bytes as f64 / 1e6,
        lookups.len()
    );

    let mut servers = Vec::new();
    if let Some(addr) = &a.urdr {
        let db = Urdr::connect(
            addr,
            a.urdr_ca.as_deref(),
            "admin",
            &env("URDR_PASSWORD"),
            DATABASE,
        )
        .map_err(|e| e.0)?;
        servers.push(Server {
            db: Box::new(db),
            data: a
                .urdr_data
                .as_ref()
                .map(|d| d.join("databases").join(DATABASE)),
            growth: false,
        });
    }
    if let Some(addr) = &a.basex {
        let db =
            BaseX::connect(addr, "admin", &env("BASEX_PASSWORD"), DATABASE).map_err(|e| e.0)?;
        servers.push(Server {
            db: Box::new(db),
            data: a.basex_data.as_ref().map(|d| d.join(DATABASE)),
            growth: false,
        });
    }
    if let Some(url) = &a.exist {
        let db = Exist::new(url, "admin", &env("EXIST_PASSWORD"), DATABASE).map_err(|e| e.0)?;
        servers.push(Server {
            db: Box::new(db),
            data: a.exist_data.clone(),
            growth: true,
        });
    }

    if let Some(addr) = &a.mysql {
        let db = MySql::connect(
            addr,
            a.mysql_user.as_deref().unwrap_or("root"),
            &env("MYSQL_PASSWORD"),
            DATABASE,
            &a.work,
        )
        .map_err(|e| e.0)?;
        servers.push(Server {
            db: Box::new(db),
            data: None,
            growth: false,
        });
    }

    let mut results = Vec::new();
    for s in &mut servers {
        results.push(measure(s, &corpus, &lookups).map_err(|e| format!("{}: {e}", s.db.name()))?);
    }
    let disagree = disagreements(&results, &lookups);

    println!();
    println!(
        "Machine: {}",
        urdr_bench::machine::Machine::current().describe()
    );
    println!();
    print!("| Dictionary {:.0} MB |", corpus_bytes as f64 / 1e6);
    for r in &results {
        if r.relational {
            print!(" {} (relational reference) |", r.name);
        } else {
            print!(" {} |", r.name);
        }
    }
    println!();
    println!("|---{}", "|---".repeat(results.len()) + "|");
    print!("| bulk load, s |");
    for r in &results {
        print!(" {:.1} |", r.load.as_secs_f64());
    }
    println!();
    print!("| size on disk ÷ XML size |");
    for r in &results {
        match r.bytes {
            Some(b) => print!(" {:.2}× |", b as f64 / corpus_bytes as f64),
            None => print!(" not measured |"),
        }
    }
    println!();
    for kind in Kind::ALL {
        print!("| {}, p99 ms |", kind.title());
        for r in &results {
            match r.kinds.get(&kind) {
                Some(k) if k.supported => print!(" {:.2} |", percentile_ms(&k.samples, 0.99)),
                _ if r.relational => print!(" not compared |"),
                _ => print!(" not supported yet |"),
            }
        }
        println!();
    }
    let mut agree = true;
    for (kind, (n, examples)) in &disagree {
        if *n > 0 {
            agree = false;
            println!();
            println!(
                "Result counts differ for {n} {} lookups, for example: {}",
                kind.id(),
                examples.join("; ")
            );
        }
    }
    for r in &results {
        for (kind, k) in &r.kinds {
            if let Some(e) = &k.first_error {
                println!();
                println!(
                    "{}: {} of {} lookups failed: {e}",
                    r.name,
                    k.errors,
                    kind.id()
                );
            }
        }
    }

    if let Some(out) = &a.out {
        let json = json!({
            "commit": std::env::var("GITHUB_SHA").ok(),
            "machine": urdr_bench::machine::Machine::current().to_json(),
            "size": a.size_label,
            "corpus_bytes": corpus_bytes,
            "files": files.len(),
            "samples": a.samples,
            "servers": results.iter().map(|r| json!({
                "name": r.name,
                "kind": if r.relational { "relational" } else { "xml" },
                "load_seconds": r.load.as_secs_f64(),
                "load_parts": r.load_parts.iter().map(|(part, d)| json!({
                    "name": part,
                    "seconds": d.as_secs_f64(),
                })).collect::<Vec<_>>(),
                "database_bytes": r.bytes,
                "size_ratio": r.bytes.map(|b| b as f64 / corpus_bytes as f64),
                "queries": Kind::ALL.iter().map(|kind| {
                    let k = r.kinds.get(kind);
                    let supported = k.is_some_and(|k| k.supported);
                    json!({
                        "id": kind.id(),
                        "name": kind.title(),
                        "supported": supported,
                        "samples": k.map_or(0, |k| k.samples.len()),
                        "errors": k.map_or(0, |k| k.errors),
                        "p50_ms": k.filter(|_| supported).map(|k| percentile_ms(&k.samples, 0.5)),
                        "p95_ms": k.filter(|_| supported).map(|k| percentile_ms(&k.samples, 0.95)),
                        "p99_ms": k.filter(|_| supported).map(|k| percentile_ms(&k.samples, 0.99)),
                        "server_p99_ms": k.filter(|k| !k.server.is_empty()).map(|k| percentile_ms(&k.server, 0.99)),
                        "bytes_per_query": k.filter(|k| !k.samples.is_empty()).map(|k| k.bytes as f64 / k.samples.len() as f64),
                        "results_per_query": k.filter(|_| supported).map(|k| {
                            let c: Vec<u64> = k.counts.iter().flatten().copied().collect();
                            c.iter().sum::<u64>() as f64 / c.len().max(1) as f64
                        }),
                    })
                }).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "disagreements": disagree.iter().map(|(kind, (n, examples))| json!({
                "id": kind.id(),
                "lookups": n,
                "examples": examples,
            })).collect::<Vec<_>>(),
        });
        std::fs::write(
            out,
            serde_json::to_vec_pretty(&json).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(agree)
}

fn main() -> ExitCode {
    match args().and_then(|a| run(&a)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("urdr-compare: the servers disagree on some result counts (see above)");
            ExitCode::from(1)
        }
        Err(e) => {
            eprintln!("urdr-compare: {e}");
            ExitCode::from(2)
        }
    }
}
