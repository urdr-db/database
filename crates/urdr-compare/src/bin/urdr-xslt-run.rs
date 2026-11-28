//! Runs one XSLT transformation on files with Urdr's XSLT engine and
//! prints how long each phase took, as JSON on standard error.
//!
//! ```text
//! urdr-xslt-run --xsl S.xsl [--source D.xml] [--it NAME] [--root DIR]
//!               [--out FILE] [--repeat N] [--stack MB] [--cores N]
//!               [name=value ...]
//! ```
//!
//! With `--repeat N` the transformation runs N times in this process,
//! as a server that is asked for it again and again: the compiled
//! stylesheet is kept between the runs (decision `stylesheet-cache`), so
//! every run after the first reads the stylesheet's texts, finds them
//! unchanged, and only parses the source, transforms and serializes.
//! Each run prints its own line.
//!
//! The transformation runs on a thread with the stack the server gives
//! queries (`urdr_server::QUERY_THREAD_STACK`, 16 MB), unless `--stack`
//! says otherwise. The thread says what it has, as the server's threads
//! do (`urdr_xq_exec::set_thread_stack`), so templates and functions may
//! nest as deeply as that stack allows.
//!
//! The transformation may use as many threads as the server gives one
//! (`urdr_xq_exec::default_cores`: the machine's cores, at most four),
//! unless `--cores N` says another number (decision `query-cores`);
//! `--cores 0` runs it on one thread with no loop divided. Each line
//! printed names the number as `cores`, so that a measurement says which
//! one it is. The result is the same for every `N`; with 0 only the
//! names `fn:generate-id` gives nodes made inside a loop differ. The
//! source document is read on the same number of threads, before the
//! transformation starts (`urdr_xslt::parse_source_on`).
//!
//! On Linux the program allocates with mimalloc, as the server does
//! (decision `memory-allocator`), so that a time measured here is the
//! time the transformation takes in the server. Elsewhere it uses the
//! system's allocator: mimalloc is built from C, which the cross-target
//! clippy jobs cannot compile.

use std::path::PathBuf;

use urdr_compare::xslt::{Job, run_kept};

/// The server's allocator (`urdr-server`'s `main.rs`).
#[cfg(target_os = "linux")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// The stack of the server's query threads.
const SERVER_STACK_MB: usize = 16;

fn main() {
    let stack = std::env::args()
        .skip_while(|a| a != "--stack")
        .nth(1)
        .map_or(SERVER_STACK_MB, |s| {
            s.parse().unwrap_or_else(|_| fail("bad --stack"))
        });
    let worker = std::thread::Builder::new()
        .stack_size(stack << 20)
        .spawn(move || {
            urdr_xq_exec::set_thread_stack(stack << 20);
            main_on_thread();
        })
        .unwrap_or_else(|e| fail(&e.to_string()));
    if worker.join().is_err() {
        fail("the transformation panicked");
    }
}

fn main_on_thread() {
    let mut job = Job {
        stylesheet: PathBuf::new(),
        source: None,
        initial_template: None,
        params: Vec::new(),
        root: PathBuf::from("/"),
        cores: urdr_xq_exec::default_cores(),
    };
    let mut out = None;
    let mut repeat = 1usize;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || {
            args.next()
                .unwrap_or_else(|| fail(&format!("{a} needs a value")))
        };
        match a.as_str() {
            "--xsl" => job.stylesheet = value().into(),
            "--source" => job.source = Some(value().into()),
            "--it" => job.initial_template = Some(value()),
            "--root" => job.root = value().into(),
            "--out" => out = Some(PathBuf::from(value())),
            "--stack" => {
                value();
            }
            "--repeat" => repeat = value().parse().unwrap_or_else(|_| fail("bad --repeat")),
            "--cores" => {
                let n: usize = value().parse().unwrap_or_else(|_| fail("bad --cores"));
                job.cores = std::num::NonZeroUsize::new(n);
            }
            p => match p.split_once('=') {
                Some((k, v)) => job.params.push((k.to_owned(), v.to_owned())),
                None => fail(&format!("unknown argument {p}")),
            },
        }
    }
    let kept = urdr_xslt::StylesheetCache::default();
    for i in 0..repeat {
        match run_kept(&job, &kept) {
            Ok((output, phases)) => {
                eprintln!(
                    "{{\"run\":{i},\"compile_ms\":{:.1},\"prepare_ms\":{:.1},\"parse_ms\":{:.1},\"transform_ms\":{:.1},\"serialize_ms\":{:.1},\"total_ms\":{:.1},\"bytes\":{},\"documents\":{},\"messages\":{},\"cores\":{}}}",
                    ms(phases.compile),
                    ms(phases.prepare),
                    ms(phases.parse),
                    ms(phases.transform),
                    ms(phases.serialize),
                    ms(phases.total()),
                    output.principal.len(),
                    output.documents.len(),
                    output.messages,
                    job.cores.map_or(0, std::num::NonZeroUsize::get),
                );
                if i + 1 == repeat
                    && let Some(out) = &out
                {
                    if let Err(e) = std::fs::write(out, &output.principal) {
                        fail(&e.to_string());
                    }
                    let dir = out.parent().map(PathBuf::from).unwrap_or_default();
                    for (href, data) in &output.documents {
                        let name = href.rsplit('/').next().unwrap_or(href);
                        let _ = std::fs::write(dir.join(name), data);
                    }
                }
            }
            Err(e) => fail(&e.0),
        }
    }
}

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn fail(message: &str) -> ! {
    eprintln!("urdr-xslt-run: {message}");
    std::process::exit(1)
}
