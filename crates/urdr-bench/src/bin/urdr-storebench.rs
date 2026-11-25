//! Stores one large XML document in a fresh database and reports the
//! time and peak memory of each step:
//!
//! ```text
//! urdr-storebench <file.xml> <work-dir> [--cache-mb M] [--split yes|no]
//!                 [--indexes yes|no] [--replace yes|no] [--stream-mb N]
//! ```
//!
//! With `--split yes` (the default) the document is parsed first, as the
//! server does on the caller's thread, and its text freed before it is
//! stored, so parsing and storing show separately; with `no` it is
//! stored from its text in one step, a batch at a time when it is over
//! 16 MB. `--indexes yes` declares a full-text index on `//item` and a
//! range index on `//item/@id` first (XMark's items), and times
//! `Catalog::index_pending` after the commit, which fills them for a
//! document stored in batches. `--replace yes` then stores the document
//! again under the same name, which removes the old version's entries.
//! `--stream-mb` sets the size above which `store_xml` stores in batches
//! (default 16; a big value stores whole, as before).
//! Peak resident memory comes from `/proc/self/status` and is reset
//! between steps on Linux.

use std::future::Future;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::Instant;

use urdr_bufmgr::BufferConfig;
use urdr_catalog::{Catalog, CollectionSettings};
use urdr_fulltext::FullTextDef;
use urdr_index::{KeyField, KeyType, NameTest, NodeTest, RangeIndexDef, Step, StepAxis};
use urdr_io::PoolFs;
use urdr_nodestore::ParsedDocument;
use urdr_storage_api::PAGE_SIZE;
use urdr_txn::{Database, DbConfig, SystemClock};
use urdr_wal::WalConfig;

const USAGE: &str = "usage: urdr-storebench <file.xml> <work-dir> [--cache-mb M] [--split yes|no] \
                     [--indexes yes|no] [--replace yes|no] [--stream-mb N]";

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

fn status_mb(field: &str) -> Option<f64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = s.lines().find(|l| l.starts_with(field))?;
    let kb: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024.0)
}

/// Prints the step's time, peak and current memory, then resets the peak.
fn step(name: &str, start: Instant) {
    let secs = start.elapsed().as_secs_f64();
    let peak = status_mb("VmHWM:").unwrap_or(0.0);
    let now = status_mb("VmRSS:").unwrap_or(0.0);
    println!("| {name} | {secs:.2} s | {peak:.0} MB | {now:.0} MB |");
    // Writing 5 to clear_refs resets VmHWM to the current RSS.
    let _ = std::fs::write("/proc/self/clear_refs", "5");
}

fn run(args: &[String]) -> Result<(), String> {
    let [file, work, rest @ ..] = args else {
        return Err(USAGE.into());
    };
    let (mut cache_mb, mut split, mut indexes, mut replace) = (1024u64, true, false, false);
    let mut stream_mb: Option<usize> = None;
    for pair in rest.chunks(2) {
        match pair {
            [k, v] if k == "--cache-mb" => cache_mb = v.parse().map_err(|_| USAGE)?,
            [k, v] if k == "--split" => split = v == "yes",
            [k, v] if k == "--indexes" => indexes = v == "yes",
            [k, v] if k == "--replace" => replace = v == "yes",
            [k, v] if k == "--stream-mb" => stream_mb = Some(v.parse().map_err(|_| USAGE)?),
            _ => return Err(USAGE.into()),
        }
    }
    let db_dir = PathBuf::from(work).join("db");
    if db_dir.exists() {
        std::fs::remove_dir_all(&db_dir).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(&db_dir).map_err(|e| e.to_string())?;
    let fs = PoolFs::new(4).map_err(|e| e.to_string())?;
    let config = DbConfig {
        buffer: BufferConfig {
            capacity: (cache_mb * 1024 * 1024 / PAGE_SIZE as u64) as usize,
            max_pages: 1 << 22,
        },
        wal: WalConfig::default(),
    };
    println!("| step | time | peak memory | memory after |");
    println!("|---|---|---|---|");
    let total = Instant::now();
    block_on(async {
        let t0 = Instant::now();
        let db = Database::create(&fs, &db_dir, *b"urdr-storebench!", config)
            .await
            .map_err(|e| e.to_string())?;
        let cat = Catalog::open(&db, Rc::new(SystemClock))
            .await
            .map_err(|e| e.to_string())?;
        if let Some(mb) = stream_mb {
            cat.set_stream_min_bytes(mb << 20);
        }
        let t = db.begin().await.map_err(|e| e.to_string())?;
        cat.create_collection(&t, "c", CollectionSettings::default())
            .await
            .map_err(|e| e.to_string())?;
        if indexes {
            cat.create_fulltext_index(&t, "c", "items", FullTextDef::elements("item"))
                .await
                .map_err(|e| e.to_string())?;
            let def = RangeIndexDef {
                target: vec![Step {
                    axis: StepAxis::Descendant,
                    kind: NodeTest::Element,
                    name: NameTest::local("item"),
                }],
                fields: vec![KeyField {
                    expr: "@id".into(),
                    ty: KeyType::String { collation: None },
                }],
            };
            cat.create_index(&t, "c", "ids", def)
                .await
                .map_err(|e| e.to_string())?;
        }
        t.commit().await.map_err(|e| e.to_string())?;
        step("open", t0);

        let t0 = Instant::now();
        let xml = std::fs::read(file).map_err(|e| e.to_string())?;
        step(&format!("read {:.0} MB", xml.len() as f64 / 1e6), t0);

        let t0 = Instant::now();
        let t = db.begin().await.map_err(|e| e.to_string())?;
        if split {
            let parsed = ParsedDocument::parse(&xml).map_err(|e| e.to_string())?;
            drop(xml);
            step("parse", t0);
            let t0 = Instant::now();
            cat.store_parsed(&t, "c", "doc.xml", parsed)
                .await
                .map_err(|e| e.to_string())?;
            step("store parsed", t0);
        } else {
            cat.store_xml(&t, "c", "doc.xml", &xml)
                .await
                .map_err(|e| e.to_string())?;
            drop(xml);
            step("store", t0);
        }
        let t0 = Instant::now();
        t.commit().await.map_err(|e| e.to_string())?;
        step("commit", t0);
        let t0 = Instant::now();
        db.checkpoint().await.map_err(|e| e.to_string())?;
        step("checkpoint", t0);
        if indexes {
            let t0 = Instant::now();
            cat.index_pending().await.map_err(|e| e.to_string())?;
            step("index pending", t0);
        }
        if replace {
            let t0 = Instant::now();
            let xml = std::fs::read(file).map_err(|e| e.to_string())?;
            let t = db.begin().await.map_err(|e| e.to_string())?;
            cat.store_xml(&t, "c", "doc.xml", &xml)
                .await
                .map_err(|e| e.to_string())?;
            drop(xml);
            t.commit().await.map_err(|e| e.to_string())?;
            step("replace", t0);
        }
        Ok::<_, String>(())
    })?;
    println!("| total | {:.2} s | | |", total.elapsed().as_secs_f64());
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
