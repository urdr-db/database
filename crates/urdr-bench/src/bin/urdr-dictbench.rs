//! The dictionary workload of `docs/benchmarks.md`, run against the
//! storage engine directly: bulk load a generated dictionary with its
//! indexes, then time lookups.
//!
//! ```text
//! urdr-dictbench <size> <work-dir> [--out results.json] [--samples N] [--cache-mb M]
//!                [--checkpoint-mb M]
//! ```
//!
//! The corpus is generated under `<work-dir>` on first use and reused; the
//! database is created fresh under `<work-dir>/db` on every run. Results
//! go to stdout as a table and, with `--out`, to a JSON file.
//!
//! Queries go through the index APIs, not XQuery: the query planner does
//! not use indexes yet (P1-02). Each lookup also reads the found nodes
//! (a partial read of their documents), as a query returning them would.

/// The server's memory allocator (decision `memory-allocator`), so that
/// these numbers match what the server does: with the system allocator,
/// allocating and freeing took about 18% of this benchmark's profile.
/// Only on Linux, where the benchmark runs: mimalloc is built from C, and
/// the cross-target clippy jobs have no C compiler for their targets.
#[cfg(target_os = "linux")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::future::Future;
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use urdr_bench::{Corpus, corpus_dir};
use urdr_bufmgr::BufferConfig;
use urdr_catalog::{Catalog, CollectionSettings};
use urdr_fulltext::{FtQuery, FullTextDef, FullTextHandle, Language, snippet};
use urdr_index::{KeyField, KeyForm, KeyType, NameTest, NodeTest, RangeIndexDef, Step, StepAxis};
use urdr_io::PoolFs;
use urdr_storage_api::{PAGE_SIZE, StorageBackend};
use urdr_txn::{Database, DbConfig, SystemClock};
use urdr_wal::WalConfig;
use urdr_xdm::{AtomicValue, NodeKind, TreeSource};

const USAGE: &str = "usage: urdr-dictbench <size> <work-dir> [--out results.json] [--samples N] [--cache-mb M] [--checkpoint-mb M] [--compact yes|no]";

/// Files stored one at a time into the loaded database, to time a
/// single save.
const STORE_ONE_FILES: usize = 8;

/// Czech UCA collation for the headword order.
const CZECH: &str = "http://www.w3.org/2013/collation/UCA?lang=cs";

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(v) = future.as_mut().poll(&mut cx) {
            return v;
        }
        thread::park();
    }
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

struct Args {
    size: u64,
    /// The size as given, for labels: `100MB`.
    size_label: String,
    work: PathBuf,
    out: Option<PathBuf>,
    samples: usize,
    cache_mb: u64,
    checkpoint_mb: u64,
    /// Compact after the load, as `urdr import` does after a big one.
    compact: bool,
}

fn args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let size_label = it.next().ok_or(USAGE)?;
    let size = parse_size(&size_label).ok_or(USAGE)?;
    let work = PathBuf::from(it.next().ok_or(USAGE)?);
    let mut a = Args {
        size,
        size_label,
        work,
        out: None,
        samples: 1000,
        cache_mb: 1024,
        checkpoint_mb: 256,
        compact: true,
    };
    while let Some(flag) = it.next() {
        let v = it.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--out" => a.out = Some(PathBuf::from(v)),
            "--samples" => a.samples = v.parse().map_err(|_| USAGE)?,
            "--cache-mb" => a.cache_mb = v.parse().map_err(|_| USAGE)?,
            "--checkpoint-mb" => a.checkpoint_mb = v.parse().map_err(|_| USAGE)?,
            "--compact" => {
                a.compact = match v.as_str() {
                    "yes" => true,
                    "no" => false,
                    _ => return Err(USAGE.into()),
                }
            }
            _ => return Err(USAGE.into()),
        }
    }
    Ok(a)
}

/// Latencies of one query kind.
#[derive(Default)]
struct Timings {
    name: &'static str,
    target_ms: f64,
    samples: Vec<Duration>,
    /// The part of each sample spent in the index, before reading nodes.
    index: Vec<Duration>,
    hits: usize,
}

impl Timings {
    fn pct(&self, p: f64) -> f64 {
        pct(&self.samples, p)
    }
}

/// The `p` quantile of `samples` in milliseconds.
fn pct(samples: &[Duration], p: f64) -> f64 {
    let mut v = samples.to_vec();
    v.sort();
    let i = ((v.len() as f64 - 1.0) * p).round() as usize;
    v.get(i).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

fn step(axis: StepAxis, kind: NodeTest, local: &str) -> Step {
    Step {
        axis,
        kind,
        name: NameTest::local(local),
    }
}

/// A tiny deterministic generator, so every run samples the same queries.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// The `search` attribute of every sub-entry: each is the accent-free
/// form of a unique headword.
fn headwords(files: &[PathBuf]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for f in files {
        let text = std::fs::read_to_string(f).map_err(|e| format!("{}: {e}", f.display()))?;
        for part in text.split("<subEntry ").skip(1) {
            if let Some(s) = part.split("search=\"").nth(1) {
                if let Some(end) = s.find('"') {
                    out.push(s[..end].to_owned());
                }
            }
        }
    }
    Ok(out)
}

fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter_map(|e| e.metadata().ok())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

/// Bytes in `dir` held by the log (`wal*` files) and by everything else.
fn log_and_data_size(dir: &Path) -> (u64, u64) {
    let mut log = 0;
    let mut data = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let len = e.metadata().map_or(0, |m| m.len());
        if e.file_name().to_string_lossy().starts_with("wal") {
            log += len;
        } else {
            data += len;
        }
    }
    (log, data)
}

/// The named trees that make up the database, grouped into the parts the
/// size breakdown reports.
const PARTS: &[(&str, &[&str])] = &[
    ("documents", &["nodes.chunks", "nodes.dir"]),
    ("path index", &["idx.path"]),
    ("value index", &["idx.value", "idx.value.meta"]),
    (
        "range index",
        &["idx.range", "idx.range.docs", "idx.range.meta"],
    ),
    (
        "full-text index",
        &["ft.post", "ft.shared", "ft.units", "ft.stats", "ft.meta"],
    ),
    ("catalog", &["catalog", "catalog.blobs"]),
];

/// Bytes a page spends on each entry besides its key and value: the slot
/// (`urdr-storage-page`).
const SLOT_BYTES: u64 = 12;

/// Bytes the entries of the named trees take in their pages: keys, values
/// with their version headers, and slots. Keys are counted whole, though a
/// page stores the prefix its keys share only once. Old versions, undo
/// pages, free pages and the unused space in pages are not in any part.
async fn part_bytes(db: &Database<PoolFs>, names: &[&str]) -> Result<u64, String> {
    let mut total = 0u64;
    for name in names {
        let tree = urdr_txn::VTree::named(db, name)
            .await
            .map_err(|e| e.to_string())?
            .tree();
        tree.scan(db.trees(), &[], |k, v| {
            total += (k.len() + v.len()) as u64 + SLOT_BYTES;
            true
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    Ok(total)
}

/// Resident memory now, in MB (Linux only).
fn rss_mb() -> Option<f64> {
    status_mb("VmRSS:")
}

/// The most resident memory the process has held so far, in MB (Linux
/// only). The load reaches it, not the lookups.
fn peak_rss_mb() -> Option<f64> {
    status_mb("VmHWM:")
}

/// Prints the peak resident memory since the last mark and starts a new
/// peak, so each phase of the run reports its own (Linux only).
fn mark_peak(phase: &str) {
    if let Some(peak) = peak_rss_mb() {
        eprintln!("  peak resident memory, {phase}: {peak:.0} MB");
    }
    // Writing 5 to clear_refs resets VmHWM to the current RSS.
    let _ = std::fs::write("/proc/self/clear_refs", "5");
}

fn status_mb(field: &str) -> Option<f64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = s.lines().find(|l| l.starts_with(field))?;
    let kb: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024.0)
}

fn run(a: &Args) -> Result<(), String> {
    let corpus = corpus_dir(&a.work, Corpus::Dictionary, a.size).map_err(|e| e.to_string())?;
    let mut files: Vec<PathBuf> = std::fs::read_dir(&corpus)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "xml"))
        .collect();
    files.sort();
    let corpus_bytes: u64 = files
        .iter()
        .filter_map(|f| f.metadata().ok())
        .map(|m| m.len())
        .sum();
    let words = headwords(&files)?;
    eprintln!(
        "corpus: {} files, {:.1} MB, {} headwords",
        files.len(),
        corpus_bytes as f64 / 1e6,
        words.len()
    );

    let db_dir = a.work.join("db");
    if db_dir.exists() {
        std::fs::remove_dir_all(&db_dir).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(&db_dir).map_err(|e| e.to_string())?;
    let fs = PoolFs::new(4).map_err(|e| e.to_string())?;
    let config = DbConfig {
        buffer: BufferConfig {
            capacity: (a.cache_mb * 1024 * 1024 / PAGE_SIZE as u64) as usize,
            max_pages: 1 << 22,
        },
        wal: WalConfig::default(),
    };

    block_on(async {
        let db = Database::create(&fs, &db_dir, *b"urdr-dictbench!!", config)
            .await
            .map_err(|e| e.to_string())?;
        let cat = Catalog::open(&db, Rc::new(SystemClock))
            .await
            .map_err(|e| e.to_string())?;
        let t = db.begin().await.map_err(|e| e.to_string())?;
        cat.create_collection(&t, "dict", CollectionSettings::default())
            .await
            .map_err(|e| e.to_string())?;
        let lemma = vec![step(StepAxis::Descendant, NodeTest::Element, "lemma")];
        cat.create_index(
            &t,
            "dict",
            "lemma-cs",
            RangeIndexDef {
                target: lemma.clone(),
                fields: vec![KeyField {
                    expr: ".".into(),
                    ty: KeyType::String {
                        collation: Some(CZECH.into()),
                    },
                }],
            },
        )
        .await
        .map_err(|e| e.to_string())?;
        // Full text over lemmas and examples, each ranked on its own.
        let mut text = FullTextDef::new(vec![
            lemma.clone(),
            vec![step(StepAxis::Descendant, NodeTest::Element, "example")],
        ]);
        text.language = Language::Czech;
        cat.create_fulltext_index(&t, "dict", "text", text)
            .await
            .map_err(|e| e.to_string())?;
        t.commit().await.map_err(|e| e.to_string())?;

        // Bulk load: one transaction per file, as `urdr import` does,
        // with the value, full-text and range indexes deferred and built
        // once at the end (decision `bulk-import`).
        let log_start = db.trees().wal().end_lsn().0;
        let start = Instant::now();
        let mut checkpoints = 0u32;
        let (mut t_store, mut t_commit, mut t_ckpt) =
            (Duration::ZERO, Duration::ZERO, Duration::ZERO);
        mark_peak("before the load");
        cat.defer_value_index("dict")
            .await
            .map_err(|e| e.to_string())?;
        for (i, f) in files.iter().enumerate() {
            let xml = std::fs::read(f).map_err(|e| e.to_string())?;
            let t0 = Instant::now();
            let t = db.begin().await.map_err(|e| e.to_string())?;
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("x");
            cat.store_xml(&t, "dict", name, &xml)
                .await
                .map_err(|e| format!("{name}: {e}"))?;
            let t1 = Instant::now();
            t.commit().await.map_err(|e| e.to_string())?;
            let t2 = Instant::now();
            // Checkpoints reclaim old versions during the load, as the
            // server's do between requests.
            if a.checkpoint_mb > 0
                && db
                    .checkpoint_if_due(a.checkpoint_mb * 1024 * 1024)
                    .await
                    .map_err(|e| e.to_string())?
            {
                checkpoints += 1;
            }
            t_store += t1 - t0;
            t_commit += t2 - t1;
            t_ckpt += t2.elapsed();
            if i % 500 == 499 {
                eprintln!(
                    "  loaded {} files in {:.1} s",
                    i + 1,
                    start.elapsed().as_secs_f64()
                );
            }
        }
        eprintln!(
            "  storing {:.1} s, commits {:.1} s, checkpoints {:.1} s",
            t_store.as_secs_f64(),
            t_commit.as_secs_f64(),
            t_ckpt.as_secs_f64()
        );
        mark_peak("storing the files");
        let t0 = Instant::now();
        cat.build_value_indexes().await.map_err(|e| e.to_string())?;
        eprintln!("  index build {:.1} s", t0.elapsed().as_secs_f64());
        mark_peak("index build");
        let t0 = Instant::now();
        db.checkpoint().await.map_err(|e| e.to_string())?;
        eprintln!("  final checkpoint {:.1} s", t0.elapsed().as_secs_f64());
        let load = start.elapsed();
        let loaded_disk = dir_size(&db_dir);
        let log_written = db.trees().wal().end_lsn().0 - log_start;
        let pages = db.trees().buffers().backend().page_count();
        eprintln!(
            "load: {:.1} s ({:.1} MB/s), database {:.1} MB ({pages} pages), {checkpoints} checkpoints during the load",
            load.as_secs_f64(),
            corpus_bytes as f64 / 1e6 / load.as_secs_f64(),
            loaded_disk as f64 / 1e6
        );

        // Compaction, as the server runs it after a big import: full-text
        // postings packed into shared records, then a packed copy that the
        // next open swaps in (decisions 77, `compaction-schedule` and
        // `fulltext-shared-records`).
        let (db, cat, compact_time) = if a.compact {
            let t0 = Instant::now();
            cat.pack_fulltext().await.map_err(|e| e.to_string())?;
            db.checkpoint().await.map_err(|e| e.to_string())?;
            eprintln!("full-text packing: {:.1} s", t0.elapsed().as_secs_f64());
            mark_peak("full-text packing");
            drop(cat);
            let target = db_dir.join("compact");
            std::fs::create_dir(&target).map_err(|e| e.to_string())?;
            // The copy's cache as the server sizes it
            // (`urdr_engine::worker::copy_pages`): the default 128 MiB, or
            // the database's own cache if smaller.
            let mut copy_config = config;
            copy_config.buffer.capacity = config
                .buffer
                .capacity
                .min(DbConfig::default().buffer.capacity);
            db.compact_into(&fs, &target, copy_config)
                .await
                .map_err(|e| e.to_string())?;
            drop(db);
            let db = Database::open(&fs, &db_dir, config)
                .await
                .map_err(|e| e.to_string())?;
            let took = t0.elapsed();
            mark_peak("compaction");
            std::fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
            let cat = Catalog::open(&db, Rc::new(SystemClock))
                .await
                .map_err(|e| e.to_string())?;
            let pages = db.trees().buffers().backend().page_count();
            eprintln!(
                "compaction: {:.1} s, database {:.1} MB ({pages} pages)",
                took.as_secs_f64(),
                dir_size(&db_dir) as f64 / 1e6
            );
            (db, cat, Some(took))
        } else {
            (db, cat, None)
        };
        let disk = dir_size(&db_dir);

        // Where the space goes. What the trees' entries do not account for
        // in the data file is slack: unused space in pages, old versions,
        // undo and free pages.
        let (log_file, data_file) = log_and_data_size(&db_dir);
        let mut parts = Vec::new();
        for (name, trees) in PARTS {
            parts.push((name.to_string(), part_bytes(&db, trees).await?));
        }
        let in_trees: u64 = parts.iter().map(|(_, b)| b).sum();
        parts.push((
            "page slack and old versions".into(),
            data_file.saturating_sub(in_trees),
        ));
        parts.push(("log file".into(), log_file));
        eprintln!(
            "log: {:.1} MB written during the load ({:.2}x the XML)",
            log_written as f64 / 1e6,
            log_written as f64 / corpus_bytes as f64
        );
        for (name, bytes) in &parts {
            eprintln!(
                "  {name:28} {:8.1} MB  {:5.2}x the XML",
                *bytes as f64 / 1e6,
                *bytes as f64 / corpus_bytes as f64
            );
        }

        let mut rng = Rng(0x5EED);
        let n = a.samples.min(words.len().max(1));
        let picks: Vec<String> = (0..n)
            .map(|_| words[rng.below(words.len())].clone())
            .collect();
        let lemma_cs = cat
            .index(&db.snapshot(), "dict", "lemma-cs")
            .await
            .map_err(|e| e.to_string())?
            .ok_or("index lost")?;
        let lemma_cs = cat.range_handle(&lemma_cs).map_err(|e| e.to_string())?;
        let docs = RefCell::new(BTreeSet::new());
        let text = cat
            .fulltext_index(&db.snapshot(), "dict", "text")
            .await
            .map_err(|e| e.to_string())?
            .ok_or("full-text index lost")?;
        let text = cat.fulltext_handle(&text).map_err(|e| e.to_string())?;
        let phrases = phrases(&cat, &db.snapshot(), &files, n, &mut rng).await?;

        let mut results: Vec<Timings> = Vec::new();
        for pass in 0..2 {
            // Pass 0 warms the cache; pass 1 is measured.
            let mut exact = Timings {
                name: "exact lemma, accent- and case-insensitive",
                target_ms: 5.0,
                ..Timings::default()
            };
            let mut prefix = Timings {
                name: "lemma prefix, first 50 in Czech order",
                target_ms: 20.0,
                ..Timings::default()
            };
            let mut path = Timings {
                name: "undeclared path: //subEntry/@search = value",
                target_ms: 50.0,
                ..Timings::default()
            };
            let mut full = Timings {
                name: "phrase in lemmas and examples, top 20 with snippets",
                target_ms: 50.0,
                ..Timings::default()
            };
            // FT-04: the two words of each phrase within five words of
            // each other in either order, and one word misspelled.
            let mut near = Timings {
                name: "two words within 5 words (NEAR/5), top 20 with snippets",
                target_ms: 50.0,
                ..Timings::default()
            };
            let mut fuzzy = Timings {
                name: "word with one letter wrong (fuzzy~), top 20 with snippets",
                target_ms: 100.0,
                ..Timings::default()
            };
            for p in &phrases {
                let words: Vec<&str> = p.split_whitespace().collect();
                let q = FtQuery::Near {
                    parts: words
                        .iter()
                        .map(|w| FtQuery::Words((*w).to_owned()))
                        .collect(),
                    distance: 5,
                    ordered: false,
                };
                // The longest word, as a reader misspells a real word.
                let long = words
                    .iter()
                    .max_by_key(|w| w.chars().count())
                    .copied()
                    .unwrap_or("");
                for (q, t) in [(q, &mut near), (misspelled(long), &mut fuzzy)] {
                    let s = db.snapshot();
                    let t0 = Instant::now();
                    let hits = cat
                        .fulltext()
                        .search(&s, &text, &q, 20)
                        .await
                        .map_err(|e| e.to_string())?;
                    t.index.push(t0.elapsed());
                    snippets(&cat, &s, &text, &q, &hits).await?;
                    t.samples.push(t0.elapsed());
                    t.hits += hits.len();
                }
            }
            for p in &phrases {
                let s = db.snapshot();
                let q = FtQuery::Words(p.clone());
                let t0 = Instant::now();
                let hits = cat
                    .fulltext()
                    .search(&s, &text, &q, 20)
                    .await
                    .map_err(|e| e.to_string())?;
                full.index.push(t0.elapsed());
                snippets(&cat, &s, &text, &q, &hits).await?;
                full.samples.push(t0.elapsed());
                full.hits += hits.len();
            }
            for w in &picks {
                let s = db.snapshot();
                // `vesmir` finds `VESMÍR`: the headword in capitals, folded.
                let query = w.to_uppercase();
                let t0 = Instant::now();
                let hits = cat
                    .values()
                    .find_eq(&s, cat.paths(), &lemma, &query, KeyForm::Folded, None)
                    .await
                    .map_err(|e| e.to_string())?;
                exact.index.push(t0.elapsed());
                read_hits(&cat, &s, &hits, &docs).await?;
                exact.samples.push(t0.elapsed());
                exact.hits += hits.len();

                let p: String = w.chars().take(3).collect();
                let hi = format!("{p}\u{FFFF}");
                let t0 = Instant::now();
                let top = cat
                    .ranges()
                    .first(
                        &s,
                        &lemma_cs,
                        Bound::Included(&[AtomicValue::string(p.as_str())]),
                        Bound::Excluded(&[AtomicValue::string(hi.as_str())]),
                        None,
                        50,
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                prefix.index.push(t0.elapsed());
                read_hits(&cat, &s, &top, &docs).await?;
                prefix.samples.push(t0.elapsed());
                prefix.hits += top.len();

                let sub = [
                    step(StepAxis::Descendant, NodeTest::Element, "subEntry"),
                    step(StepAxis::Child, NodeTest::Attribute, "search"),
                ];
                let t0 = Instant::now();
                let hits = cat
                    .values()
                    .find_eq(&s, cat.paths(), &sub, w, KeyForm::Exact, None)
                    .await
                    .map_err(|e| e.to_string())?;
                path.index.push(t0.elapsed());
                read_hits(&cat, &s, &hits, &docs).await?;
                path.samples.push(t0.elapsed());
                path.hits += hits.len();
            }
            if pass == 1 {
                results = vec![exact, prefix, path, full, near, fuzzy];
            }
        }

        // Storing one more file into the loaded database, as a user saving
        // a document does: its index entries go in at once, each to its
        // own place in the indexes. Last, so the lookups above do not see
        // the copies.
        let mut store_one: Vec<Duration> = Vec::new();
        let step_by = (files.len() / STORE_ONE_FILES).max(1);
        for f in files.iter().step_by(step_by).take(STORE_ONE_FILES) {
            let xml = std::fs::read(f).map_err(|e| e.to_string())?;
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("x");
            let t0 = Instant::now();
            let t = db.begin().await.map_err(|e| e.to_string())?;
            cat.store_xml(&t, "dict", &format!("more-{name}"), &xml)
                .await
                .map_err(|e| format!("{name}: {e}"))?;
            t.commit().await.map_err(|e| e.to_string())?;
            store_one.push(t0.elapsed());
        }
        let store_bytes = files
            .iter()
            .step_by(step_by)
            .take(STORE_ONE_FILES)
            .filter_map(|f| f.metadata().ok())
            .map(|m| m.len())
            .sum::<u64>()
            / store_one.len().max(1) as u64;

        let machine = urdr_bench::machine::Machine::current();
        println!();
        println!("Machine: {}", machine.describe());
        println!();
        println!(
            "| Dictionary {:.0} MB | target | p50 ms | p95 ms | p99 ms | index part p50 / p99 ms | hits/query |",
            corpus_bytes as f64 / 1e6
        );
        println!("| --- | --- | --- | --- | --- | --- | --- |");
        println!(
            "| bulk load, indexes included | 3 min at 1 GB | {:.1} s total | | | | |",
            load.as_secs_f64()
        );
        if let Some(t) = compact_time {
            println!(
                "| compaction after the load | | {:.1} s total | | | | |",
                t.as_secs_f64()
            );
        }
        for r in &results {
            println!(
                "| {} | {} ms | {:.2} | {:.2} | {:.2} | {:.2} / {:.2} | {:.1} |",
                r.name,
                r.target_ms,
                r.pct(0.5),
                r.pct(0.95),
                r.pct(0.99),
                pct(&r.index, 0.5),
                pct(&r.index, 0.99),
                r.hits as f64 / r.samples.len().max(1) as f64
            );
        }
        println!(
            "| store one more file ({:.0} KB), one transaction | | {:.0} | | max {:.0} | | |",
            store_bytes as f64 / 1e3,
            pct(&store_one, 0.5),
            pct(&store_one, 1.0)
        );
        let rss = rss_mb().unwrap_or(0.0);
        let peak = peak_rss_mb();
        println!(
            "| database on disk | | {:.1} MB | | | | |",
            disk as f64 / 1e6
        );
        println!("| resident memory | 2 GB at 1 GB | {rss:.0} MB | | | | |");
        if let Some(peak) = peak {
            println!("| peak resident memory | | {peak:.0} MB | | | | |");
        }

        if let Some(out) = &a.out {
            let json = serde_json::json!({
                "commit": std::env::var("GITHUB_SHA").ok(),
                "runner": std::env::var("RUNNER_OS").ok(),
                "machine": machine.to_json(),
                "cache_mb": a.cache_mb,
                "checkpoint_mb": a.checkpoint_mb,
                "corpus_bytes": corpus_bytes,
                "files": files.len(),
                "size": a.size_label,
                "load_seconds": load.as_secs_f64(),
                "checkpoints": checkpoints,
                "database_bytes": disk,
                "database_bytes_loaded": loaded_disk,
                "compact_seconds": compact_time.map(|t| t.as_secs_f64()),
                "log_written_bytes": log_written,
                "parts": parts.iter().map(|(name, bytes)| serde_json::json!({
                    "name": name,
                    "bytes": bytes,
                })).collect::<Vec<_>>(),
                "store_one": {
                    "bytes": store_bytes,
                    "p50_ms": pct(&store_one, 0.5),
                    "max_ms": pct(&store_one, 1.0),
                    "samples": store_one.len(),
                },
                "resident_mb": rss,
                "peak_resident_mb": peak,
                "queries": results.iter().map(|r| serde_json::json!({
                    "name": r.name,
                    "target_ms": r.target_ms,
                    "p50_ms": r.pct(0.5),
                    "p95_ms": r.pct(0.95),
                    "p99_ms": r.pct(0.99),
                    "index_p50_ms": pct(&r.index, 0.5),
                    "index_p99_ms": pct(&r.index, 0.99),
                    "samples": r.samples.len(),
                    "hits_per_query": r.hits as f64 / r.samples.len().max(1) as f64,
                })).collect::<Vec<_>>(),
            });
            std::fs::write(
                out,
                serde_json::to_vec_pretty(&json).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
        }
        Ok::<(), String>(())
    })
}

/// Reads the found nodes of each document (only the parts holding them,
/// decision 61) and each node's string value, as a query returning them
/// would.
async fn read_hits(
    cat: &Catalog<PoolFs>,
    s: &urdr_txn::Snapshot,
    hits: &[urdr_index::ValueHit],
    seen: &RefCell<BTreeSet<u64>>,
) -> Result<(), String> {
    let mut by_doc: std::collections::BTreeMap<u64, Vec<&urdr_index::ValueHit>> =
        std::collections::BTreeMap::new();
    for h in hits {
        by_doc.entry(h.posting.doc).or_default().push(h);
    }
    for (doc, hs) in by_doc {
        seen.borrow_mut().insert(doc);
        let labels: Vec<_> = hs.iter().map(|h| h.posting.label.clone()).collect();
        let d = cat
            .nodes()
            .read_partial(s, doc, &labels)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("document vanished")?;
        for h in hs {
            let k = d.find(&h.posting.label).ok_or("node vanished")?;
            std::hint::black_box(d.string_value(k));
        }
    }
    Ok(())
}

/// A fuzzy search for `word` with its middle letter changed, allowing the
/// edits its length gives (`vesmyr~`): one edit away from the word as
/// written.
fn misspelled(word: &str) -> FtQuery {
    let mut chars: Vec<char> = word.chars().collect();
    let mid = chars.len() / 2;
    if let Some(c) = chars.get_mut(mid) {
        *c = if *c == 'x' { 'q' } else { 'x' };
    }
    FtQuery::Fuzzy(chars.into_iter().collect(), None)
}

/// Up to `n` two-word phrases from the `example` elements of the stored
/// documents, picked at random places.
async fn phrases(
    cat: &Catalog<PoolFs>,
    s: &urdr_txn::Snapshot,
    files: &[PathBuf],
    n: usize,
    rng: &mut Rng,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for f in files {
        if out.len() >= n {
            break;
        }
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("x");
        let Some(doc) = cat
            .read_xml(s, "dict", name)
            .await
            .map_err(|e| e.to_string())?
        else {
            continue;
        };
        let mut stack = vec![doc.root()];
        while let Some(k) = stack.pop() {
            let mut c = doc.first_child(k);
            while let Some(x) = c {
                stack.push(x);
                c = doc.next_sibling(x);
            }
            if doc.kind(k) != NodeKind::Element
                || TreeSource::name(&*doc, k).is_none_or(|q| q.local_name() != "example")
            {
                continue;
            }
            let text = doc.string_value(k);
            let words: Vec<&str> = text
                .split_whitespace()
                .filter(|w| w.chars().all(char::is_alphabetic))
                .collect();
            if words.len() >= 2 && out.len() < n {
                let i = rng.below(words.len() - 1);
                out.push(format!("{} {}", words[i], words[i + 1]));
            }
        }
    }
    Ok(out)
}

/// Reads the units found (only the parts of their documents holding them)
/// and cuts a snippet of each, as a search page would.
async fn snippets(
    cat: &Catalog<PoolFs>,
    s: &urdr_txn::Snapshot,
    index: &FullTextHandle,
    query: &FtQuery,
    hits: &[urdr_fulltext::FtHit],
) -> Result<(), String> {
    let terms = index.highlight_terms(query);
    let mut by_doc: std::collections::BTreeMap<u64, Vec<&urdr_fulltext::FtHit>> =
        std::collections::BTreeMap::new();
    for h in hits {
        by_doc.entry(h.doc).or_default().push(h);
    }
    for (doc, hs) in by_doc {
        let labels: Vec<_> = hs.iter().map(|h| h.label.clone()).collect();
        let d = cat
            .nodes()
            .read_partial(s, doc, &labels)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("document vanished")?;
        for h in hs {
            let k = d.find(&h.label).ok_or("node vanished")?;
            let unit = index.read(&d, k);
            std::hint::black_box(snippet(&unit, &terms, 160));
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match args().and_then(|a| run(&a)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("urdr-dictbench: {e}");
            ExitCode::FAILURE
        }
    }
}
