//! How fast stored documents are read through the engine, alone and with
//! several clients at once (performance review of 25 Nov 2026, findings
//! R2, R3 and R6).
//!
//! ```text
//! urdr-readbench <size> <work-dir> [--seconds N] [--clients N] [--xmark SCALE]
//!                [--scan QUERY]
//! ```
//!
//! The dictionary corpus is generated under `<work-dir>` on first use, and
//! stored once into a database under `<work-dir>/readbench-<size>`, which
//! later runs reuse: before-and-after runs read the same files. Each
//! measurement runs for `--seconds` (3 by default):
//!
//! - whole documents fetched and serialized, by one client and by
//!   `--clients` (4 by default) at once;
//! - indexed lookups of one entry, by one client and by several;
//! - how long an indexed lookup waits while another client scans the
//!   whole collection (with `--scan`, runs that query instead);
//! - one big document (XMark at `--xmark`, 0.1 by default: about 10 MB)
//!   fetched whole.
//!
//! It uses mimalloc, as the server does (decision `memory-allocator`), on
//! Linux, where the benchmark runs: mimalloc is built from C, and the
//! cross-target clippy jobs cannot compile it.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use urdr_bench::{Corpus, corpus_dir, xmark_file};
use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, QueryRequest, ScramCredential, Session,
    StoreMode,
};

#[cfg(target_os = "linux")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

const USAGE: &str = "usage: urdr-readbench <size> <work-dir> [--seconds N] [--clients N] [--xmark SCALE] [--scan QUERY]";

const DB: &str = "bench";

/// A query no index answers: every document is read whole, and walked.
const SCAN: &str =
    "sum(for $d in collection(\"bench/dict\") return count($d//lemma[string-length(.) > 3]))";

struct Args {
    size: u64,
    label: String,
    work: PathBuf,
    seconds: f64,
    clients: usize,
    xmark: f64,
    scan: String,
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
    let label = it.next().ok_or(USAGE)?;
    let size = parse_size(&label).ok_or(USAGE)?;
    let work = PathBuf::from(it.next().ok_or(USAGE)?);
    let mut a = Args {
        size,
        label,
        work,
        seconds: 3.0,
        clients: 4,
        xmark: 0.1,
        scan: SCAN.to_owned(),
    };
    while let Some(flag) = it.next() {
        let v = it.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--seconds" => a.seconds = v.parse().map_err(|_| USAGE)?,
            "--clients" => a.clients = v.parse().map_err(|_| USAGE)?,
            "--xmark" => a.xmark = v.parse().map_err(|_| USAGE)?,
            "--scan" => a.scan = v,
            _ => return Err(USAGE.into()),
        }
    }
    Ok(a)
}

fn err(e: EngineError) -> String {
    format!("{}: {}", e.code, e.message)
}

/// Runs `query` and returns its items as text.
fn run(s: &Session, query: &str) -> Result<Vec<String>, String> {
    let request = QueryRequest {
        query: query.to_owned(),
        ..QueryRequest::default()
    };
    let items = s.execute(&request, &CancelToken::new()).map_err(err)?;
    items
        .map(|i| {
            i.map(|i| String::from_utf8_lossy(&i.data).into_owned())
                .map_err(err)
        })
        .collect()
}

/// Opens the database under `dir`, storing the corpus first if it is new.
/// Returns the engine, the stored documents' names, and the big
/// document's size.
fn open(a: &Args) -> Result<(Engine, Vec<String>, usize), String> {
    let io = |e: std::io::Error| e.to_string();
    let corpus = corpus_dir(&a.work, Corpus::Dictionary, a.size).map_err(io)?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(&corpus)
        .map_err(io)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    files.sort();
    let names: Vec<String> = files
        .iter()
        .filter_map(|f| f.file_name().and_then(|n| n.to_str()).map(str::to_owned))
        .collect();
    let big = std::fs::read(xmark_file(&a.work, a.xmark).map_err(io)?).map_err(io)?;
    let dir = a.work.join(format!("readbench-{}", a.label));
    let fresh = !dir.exists();
    if fresh {
        std::fs::create_dir_all(&dir).map_err(io)?;
    }
    let admin = ScramCredential::new("a long enough password", 4096).map_err(|e| e.to_string())?;
    let engine = Engine::open(&dir, Arc::new(AccessControl::in_memory(admin))).map_err(err)?;
    if fresh {
        let s = engine.session("admin");
        let stored = store(&s, &files, &names, &big);
        if let Err(e) = stored {
            drop(engine);
            let _ = std::fs::remove_dir_all(&dir);
            return Err(e);
        }
    }
    Ok((engine, names, big.len()))
}

fn store(s: &Session, files: &[PathBuf], names: &[String], big: &[u8]) -> Result<(), String> {
    let start = Instant::now();
    s.create_database(DB).map_err(err)?;
    s.create_collection(DB, "dict").map_err(err)?;
    s.create_collection(DB, "big").map_err(err)?;
    for (f, name) in files.iter().zip(names) {
        let xml = std::fs::read(f).map_err(|e| e.to_string())?;
        s.store_document(DB, &format!("dict/{name}"), StoreMode::Create, xml)
            .map_err(err)?;
    }
    s.store_document(DB, "big/xmark.xml", StoreMode::Create, big.to_vec())
        .map_err(err)?;
    eprintln!(
        "stored {} files in {:.1} s",
        files.len() + 1,
        start.elapsed().as_secs_f64()
    );
    Ok(())
}

/// Latencies of one kind of request, in microseconds.
#[derive(Default)]
struct Timings(Vec<u64>);

impl Timings {
    fn pct(&mut self, p: f64) -> f64 {
        if self.0.is_empty() {
            return 0.0;
        }
        self.0.sort_unstable();
        let i = ((self.0.len() - 1) as f64 * p).round() as usize;
        self.0[i] as f64 / 1000.0
    }
}

/// Runs `work` on `clients` threads for `seconds`; `work` gets the
/// client's number and how many requests it made so far. Returns the
/// requests per second and every latency.
fn load<W>(engine: &Engine, clients: usize, seconds: f64, work: W) -> Result<(f64, Timings), String>
where
    W: Fn(&Session, usize, u64) -> Result<(), String> + Sync,
{
    let stop = AtomicBool::new(false);
    let done = AtomicU64::new(0);
    let start = Instant::now();
    let all = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..clients)
            .map(|c| {
                let (stop, done, work) = (&stop, &done, &work);
                scope.spawn(move || -> Result<Vec<u64>, String> {
                    let s = engine.session("admin");
                    let mut times = Vec::new();
                    let mut n = 0;
                    while !stop.load(Ordering::Relaxed) {
                        let t = Instant::now();
                        work(&s, c, n)?;
                        times.push(t.elapsed().as_micros() as u64);
                        n += 1;
                        done.fetch_add(1, Ordering::Relaxed);
                    }
                    Ok(times)
                })
            })
            .collect();
        std::thread::sleep(Duration::from_secs_f64(seconds));
        stop.store(true, Ordering::Relaxed);
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| Err("a client panicked".into())))
            .collect::<Result<Vec<_>, String>>()
    })?;
    let elapsed = start.elapsed().as_secs_f64();
    let times: Vec<u64> = all.into_iter().flatten().collect();
    Ok((times.len() as f64 / elapsed, Timings(times)))
}

fn bench(a: &Args) -> Result<(), String> {
    let (engine, names, big_bytes) = open(a)?;
    let s = engine.session("admin");
    let entries: u64 = run(&s, "count(collection(\"bench/dict\")//entry)")?
        .first()
        .and_then(|n| n.parse().ok())
        .ok_or("no entry count")?;
    let doc_bytes = s
        .retrieve_document(DB, &format!("dict/{}", names[0]))
        .map_err(err)?
        .len();
    println!(
        "{} documents of about {} KB, {entries} entries; {} clients, {} s each",
        names.len(),
        doc_bytes / 1000,
        a.clients,
        a.seconds
    );
    println!("| Measure | 1 client | {} clients | Gain |", a.clients);
    println!("| --- | --- | --- | --- |");

    let fetch = |s: &Session, c: usize, n: u64| {
        let name = &names[(c * 7919 + n as usize * 31) % names.len()];
        s.retrieve_document(DB, &format!("dict/{name}"))
            .map(drop)
            .map_err(err)
    };
    let (one, _) = load(&engine, 1, a.seconds, fetch)?;
    let (many, _) = load(&engine, a.clients, a.seconds, fetch)?;
    println!(
        "| Whole documents per second | {one:.0} ({:.0} MB/s) | {many:.0} | {:.1}x |",
        one * doc_bytes as f64 / 1e6,
        many / one
    );

    let lookup = |s: &Session, c: usize, n: u64| {
        let num = (c as u64 * 7919 + n * 31) % entries + 1;
        let q = format!("collection(\"bench/dict\")//entry[@num = \"{num}\"]/@search/string()");
        match run(s, &q)?.len() {
            1 => Ok(()),
            n => Err(format!("entry {num} found {n} times")),
        }
    };
    let (one, mut t1) = load(&engine, 1, a.seconds, lookup)?;
    let (many, _) = load(&engine, a.clients, a.seconds, lookup)?;
    println!(
        "| Indexed lookups per second | {one:.0} (p50 {:.2} ms, p99 {:.2} ms) | {many:.0} | {:.1}x |",
        t1.pct(0.5),
        t1.pct(0.99),
        many / one
    );

    // Lookups beside a scan of the whole collection.
    let t = Instant::now();
    run(&s, &a.scan)?;
    let scan_alone = t.elapsed();
    let stop = AtomicBool::new(false);
    let (scans, mut beside) = std::thread::scope(|scope| {
        let scanner = scope.spawn(|| -> Result<u64, String> {
            let s = engine.session("admin");
            let mut n = 0;
            while !stop.load(Ordering::Relaxed) {
                run(&s, &a.scan)?;
                n += 1;
            }
            Ok(n)
        });
        let seconds = a.seconds.max(scan_alone.as_secs_f64() * 2.5);
        let beside = load(&engine, 1, seconds, lookup);
        stop.store(true, Ordering::Relaxed);
        let scans = scanner
            .join()
            .unwrap_or_else(|_| Err("the scan panicked".into()))?;
        beside.map(|(_, t)| (scans, t))
    })?;
    println!();
    println!(
        "Collection scan alone: {:.0} ms. Lookups beside {scans} scans: p50 {:.2} ms, p99 {:.2} ms, slowest {:.1} ms.",
        scan_alone.as_secs_f64() * 1e3,
        beside.pct(0.5),
        beside.pct(0.99),
        beside.pct(1.0)
    );

    let big = |s: &Session, _: usize, _: u64| {
        s.retrieve_document(DB, "big/xmark.xml")
            .map(drop)
            .map_err(err)
    };
    let (_, mut t) = load(&engine, 1, a.seconds, big)?;
    let ms = t.pct(0.5);
    println!(
        "One {:.1} MB document fetched whole: {ms:.0} ms ({:.0} MB/s).",
        big_bytes as f64 / 1e6,
        big_bytes as f64 / 1e3 / ms
    );
    Ok(())
}

fn work_dir_ok(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
}

fn main() -> ExitCode {
    let result = args().and_then(|a| {
        work_dir_ok(&a.work)?;
        bench(&a)
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
