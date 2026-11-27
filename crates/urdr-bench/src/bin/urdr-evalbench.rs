//! How much work the query evaluator does per item (performance review of
//! 25 Nov 2026, finding Q4).
//!
//! ```text
//! urdr-evalbench <work-dir> [--case NAME] [--runs N] [--scale F]
//!                [--untimed N] [--out FILE] [--old] [--cores N] [--list]
//! ```
//!
//! Each case is one small query or stylesheet that does the same thing for
//! every item: a loop turn, a function call, a constructed element, a node
//! on a path. The program evaluates it over many items and prints the time
//! per item, so a change to the evaluator shows as a change of that one
//! number. The document cases read an XMark document, generated under
//! `<work-dir>` on first use and parsed into memory; no database is
//! involved. Parsing, analysis and planning are not measured.
//!
//! It is run by hand, before and after a change to the evaluator; nothing
//! runs it automatically. `scripts/evalbench-instructions.sh` counts the
//! CPU instructions per item instead, which, unlike the time, are the same
//! on every run: it runs each case under valgrind with `--untimed 0` and
//! with `--untimed 1` and takes the difference.
//!
//! - `--scale` multiplies the number of items (1 by default: a million
//!   loop turns and a 10 MB document).
//! - `--runs` is how often each case is measured after one warm-up run (5
//!   by default); the table shows the median and the fastest run.
//! - `--untimed N` runs each case N times after the warm-up run, takes no
//!   times and prints `case items` lines only. N may be 0.
//! - `--out` also writes the results as JSON.
//! - `--old` runs the query cases the way every function body ran before
//!   function bodies were prepared (`DynamicContext::old_evaluation`), to
//!   compare the two ways in one build. The stylesheet cases take no notice
//!   of it.
//! - `--cores N` lets each case use N threads (`DynamicContext::cores`,
//!   decision `query-cores`); without it a case runs as it did before the
//!   option. `--cores 1` shows what the option costs by itself.
//!
//! It uses mimalloc, as the server does (decision `memory-allocator`), on
//! Linux, where the benchmark runs: mimalloc is built from C, and the
//! cross-target clippy jobs cannot compile it.

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use urdr_xdm::Item;
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::{Op, lower};
use urdr_xq_syntax::{Language, Version};
use urdr_xslt::{CompileOptions, Entry, TransformOptions};

#[cfg(target_os = "linux")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

const USAGE: &str = "usage: urdr-evalbench <work-dir> [--case NAME] [--runs N] [--scale F] [--untimed N] [--out FILE] [--old] [--cores N] [--list]";

/// The stack of the server's query threads (`urdr_server::QUERY_THREAD_STACK`).
const STACK: usize = 16 << 20;

/// Loop turns at scale 1.
const TURNS: f64 = 1_000_000.0;

/// The XMark scale factor at scale 1: about 10 MB and 173,000 elements.
const XMARK: f64 = 0.1;

/// What a case evaluates.
#[derive(Clone, Copy)]
enum Work {
    /// A query with no input. `TURNS` in its text stands for the number
    /// of turns, and `per_turn` scales it for the slower cases. A turn is
    /// `each` items: 1 but where a turn does the same thing many times.
    Loop {
        query: &'static str,
        per_turn: f64,
        each: usize,
    },
    /// A query over the document; `items` selects what it is counted per.
    Document {
        query: &'static str,
        items: &'static str,
    },
    /// A stylesheet applied to the document, counted per `items`.
    Stylesheet {
        xsl: &'static str,
        items: &'static str,
    },
}

struct Case {
    name: &'static str,
    what: &'static str,
    work: Work,
}

const CASES: &[Case] = &[
    Case {
        name: "loop",
        what: "a `for` turn with an addition",
        work: Work::Loop {
            query: "for $i in 1 to TURNS return $i + 1",
            per_turn: 1.0,
            each: 1,
        },
    },
    Case {
        name: "builtin",
        what: "a `for` turn that calls a built-in function",
        work: Work::Loop {
            query: "for $i in 1 to TURNS return abs($i)",
            per_turn: 1.0,
            each: 1,
        },
    },
    Case {
        name: "call",
        what: "a `for` turn that calls a declared function",
        work: Work::Loop {
            query: "declare function local:f($x) { $x + 1 }; \
                    for $i in 1 to TURNS return local:f($i)",
            per_turn: 1.0,
            each: 1,
        },
    },
    Case {
        name: "recursion",
        what: "a call of a declared function that calls itself twice",
        work: Work::Loop {
            query: "declare function local:fib($n) { \
                    if ($n < 2) then $n else local:fib($n - 1) + local:fib($n - 2) }; \
                    for $i in 1 to TURNS return local:fib(15 + $i * 0)",
            per_turn: 0.001,
            // `local:fib(15)` is 1,973 calls.
            each: 1973,
        },
    },
    Case {
        name: "guarded",
        what: "a call of a declared function with `try`, `typeswitch`, `some` and a map",
        work: Work::Loop {
            query: "declare function local:g($x) { try { \
                    typeswitch ($x) case xs:string return 0 default return \
                    if (some $y in ($x, 0) satisfies $y lt 0) then 0 \
                    else map:size(map { 'k': $x }) } catch * { -1 } }; \
                    for $i in 1 to TURNS return local:g($i)",
            per_turn: 0.5,
            each: 1,
        },
    },
    Case {
        name: "paths",
        what: "a call of a declared function with paths, axis steps and predicates",
        work: Work::Loop {
            query: "declare function local:p($n, $i) { \
                    if ($n/b[@k]/@k = '1' and $n/b[2]/parent::a[@x]) \
                    then $n/b[last()]/preceding-sibling::b[1] ! string(.) else $i }; \
                    let $e := <a x=\"1\"><b k=\"1\">1</b><b>2</b><c/></a> \
                    for $i in 1 to TURNS return local:p($e, $i)",
            per_turn: 0.2,
            each: 1,
        },
    },
    Case {
        name: "construct",
        what: "an element with an attribute and a child, constructed",
        work: Work::Loop {
            query: "for $i in 1 to TURNS return <a b=\"{$i}\"><c>{$i}</c></a>",
            per_turn: 0.2,
            each: 1,
        },
    },
    Case {
        name: "construct-into",
        what: "the same element, constructed in a loop inside its parent",
        work: Work::Loop {
            query: "<r>{ for $i in 1 to TURNS return <a b=\"{$i}\"><c>{$i}</c></a> }</r>/a",
            per_turn: 0.2,
            each: 1,
        },
    },
    Case {
        name: "construct-call",
        what: "the same element, made by a declared function called inside the parent",
        work: Work::Loop {
            query: "declare function local:a($i) { <a b=\"{$i}\"><c>{$i}</c></a> }; \
                    <r>{ for $i in 1 to TURNS return local:a($i) }</r>/a",
            per_turn: 0.2,
            each: 1,
        },
    },
    Case {
        name: "walk",
        what: "an element reached on `//*`",
        work: Work::Document {
            query: "count(//*)",
            items: "//*",
        },
    },
    Case {
        name: "predicate",
        what: "an element tested with `[@id]`",
        work: Work::Document {
            query: "count(//*[@id])",
            items: "//*",
        },
    },
    Case {
        name: "compare",
        what: "an element tested with `[@id = 'person0']`",
        work: Work::Document {
            query: "count(//*[@id = 'person0'])",
            items: "//*",
        },
    },
    Case {
        name: "xslt-copy",
        what: "a node copied by the identity stylesheet",
        work: Work::Stylesheet {
            xsl: IDENTITY,
            items: "//node() | //@*",
        },
    },
    Case {
        name: "xslt-templates",
        what: "a node given to a template that makes an element",
        work: Work::Stylesheet {
            xsl: TEMPLATES,
            items: "//node()",
        },
    },
];

/// The identity stylesheet of the comparison with other processors
/// (`crates/urdr-compare/xslt/xsl/identity.xsl`).
const IDENTITY: &str = r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:mode on-no-match="shallow-copy"/>
</xsl:stylesheet>"#;

/// One template call, one constructed element and one attribute value
/// template for each element; one template call for each text node.
const TEMPLATES: &str = r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:template match="*"><e n="{local-name()}"><xsl:apply-templates/></e></xsl:template>
  <xsl:template match="text()"><xsl:value-of select="."/></xsl:template>
</xsl:stylesheet>"#;

struct Args {
    work: PathBuf,
    case: Option<String>,
    runs: usize,
    scale: f64,
    untimed: Option<usize>,
    out: Option<PathBuf>,
    old: bool,
    cores: Option<NonZeroUsize>,
    list: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        work: PathBuf::new(),
        case: None,
        runs: 5,
        scale: 1.0,
        untimed: None,
        out: None,
        old: false,
        cores: None,
        list: false,
    };
    let mut work = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--case" => args.case = Some(value()?),
            "--runs" => {
                args.runs = value()?.parse().map_err(|_| "bad --runs".to_owned())?;
            }
            "--scale" => {
                args.scale = value()?.parse().map_err(|_| "bad --scale".to_owned())?;
            }
            "--out" => args.out = Some(value()?.into()),
            "--untimed" => {
                args.untimed = Some(value()?.parse().map_err(|_| "bad --untimed".to_owned())?);
            }
            "--old" => args.old = true,
            "--cores" => {
                args.cores = Some(value()?.parse().map_err(|_| "bad --cores".to_owned())?);
            }
            "--list" => args.list = true,
            _ if a.starts_with("--") => return Err(format!("unknown option {a}")),
            _ if work.is_none() => work = Some(PathBuf::from(a)),
            _ => return Err(format!("unexpected argument {a}")),
        }
    }
    if args.runs == 0 || !args.scale.is_finite() || args.scale <= 0.0 {
        return Err("--runs and --scale must be more than 0".to_owned());
    }
    if let Some(name) = &args.case
        && !CASES.iter().any(|c| c.name == name)
    {
        return Err(format!("unknown case {name}; --list shows the cases"));
    }
    match work {
        Some(work) => args.work = work,
        None if args.list => {}
        None => return Err("no work directory given".to_owned()),
    }
    Ok(args)
}

/// The measured part of a case.
///
/// Never inlined, and the call of `run` stays a call because its result
/// passes through `black_box`, so a profile shows the measured work under
/// this function's name.
#[inline(never)]
fn evalbench_measured(run: &mut dyn FnMut() -> Result<(), String>) -> Result<(), String> {
    let result = run();
    std::hint::black_box(result)
}

fn plan(query: &str) -> Result<Op, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(query, &ctx, &NoModules).map_err(|e| e.to_string())?;
    lower(&module).map_err(|e| e.to_string())
}

/// How the cases are run: `--old` and `--cores`.
#[derive(Clone, Copy, Default)]
struct How {
    old: bool,
    cores: Option<NonZeroUsize>,
}

fn context(doc: Option<&Item>, how: How) -> DynamicContext {
    DynamicContext {
        context_item: doc.cloned(),
        old_evaluation: how.old,
        cores: how.cores,
        ..DynamicContext::default()
    }
}

/// How many items `select` gives over the document.
fn count(select: &str, doc: &Item) -> Result<usize, String> {
    let seq = evaluate_to_sequence(&plan(select)?, &context(Some(doc), How::default()))
        .map_err(|e| e.to_string())?;
    Ok(seq.len())
}

/// A case made ready: the number of items and what to run for each
/// measurement.
struct Ready<'a> {
    items: usize,
    run: Box<dyn FnMut() -> Result<(), String> + 'a>,
}

fn ready<'a>(
    case: &Case,
    scale: f64,
    how: How,
    doc: Option<&'a Item>,
) -> Result<Ready<'a>, String> {
    let document = || doc.ok_or_else(|| "no document".to_owned());
    match case.work {
        Work::Loop {
            query,
            per_turn,
            each,
        } => {
            // More than 0 and far below 2^53, so the conversion is exact.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let turns = (TURNS * per_turn * scale).round().max(1.0) as usize;
            let plan = plan(&query.replace("TURNS", &turns.to_string()))?;
            Ok(Ready {
                items: turns * each,
                run: Box::new(move || {
                    let seq = evaluate_to_sequence(&plan, &context(None, how))
                        .map_err(|e| e.to_string())?;
                    if seq.len() == turns {
                        Ok(())
                    } else {
                        Err(format!("{} items, not {turns}", seq.len()))
                    }
                }),
            })
        }
        Work::Document { query, items } => {
            let doc = document()?;
            let items = count(items, doc)?;
            let plan = plan(query)?;
            Ok(Ready {
                items,
                run: Box::new(move || {
                    evaluate_to_sequence(&plan, &context(Some(doc), how))
                        .map(drop)
                        .map_err(|e| e.to_string())
                }),
            })
        }
        Work::Stylesheet { xsl, items } => {
            let doc = document()?;
            let items = count(items, doc)?;
            let stylesheet = urdr_xslt::read_stylesheet(
                xsl.as_bytes(),
                "urdr-evalbench.xsl",
                &CompileOptions::default(),
            )
            .map_err(|e| e.to_string())?;
            let prepared = urdr_xslt::prepare(&stylesheet, Some(&Entry::Mode(None)))
                .map_err(|e| e.to_string())?;
            Ok(Ready {
                items,
                run: Box::new(move || {
                    urdr_xslt::run(
                        &stylesheet,
                        &prepared,
                        TransformOptions {
                            context_item: Some(doc.clone()),
                            cores: how.cores,
                            ..TransformOptions::default()
                        },
                    )
                    .map(drop)
                    .map_err(|e| e.to_string())
                }),
            })
        }
    }
}

struct Measured {
    name: &'static str,
    what: &'static str,
    items: usize,
    median_ns: f64,
    fastest_ns: f64,
}

fn measure(args: &Args) -> Result<Vec<Measured>, String> {
    let cases: Vec<&Case> = CASES
        .iter()
        .filter(|c| args.case.as_deref().is_none_or(|name| name == c.name))
        .collect();
    let doc = if cases.iter().any(|c| !matches!(c.work, Work::Loop { .. })) {
        let path = urdr_bench::xmark_file(&args.work, XMARK * args.scale)
            .map_err(|e| format!("cannot generate the document: {e}"))?;
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let tree = urdr_xml_parse::parse_tree(&bytes, urdr_xml_parse::ParseOptions::default())
            .map_err(|e| e.to_string())?;
        Some(Item::Node(tree.root_handle()))
    } else {
        None
    };
    let mut out = Vec::new();
    for case in cases {
        let mut ready = ready(
            case,
            args.scale,
            How {
                old: args.old,
                cores: args.cores,
            },
            doc.as_ref(),
        )
        .map_err(|e| format!("{}: {e}", case.name))?;
        // The first run fills caches (of the document, of the plan) and is
        // not measured.
        (ready.run)().map_err(|e| format!("{}: {e}", case.name))?;
        if let Some(n) = args.untimed {
            for _ in 0..n {
                evalbench_measured(&mut ready.run).map_err(|e| format!("{}: {e}", case.name))?;
            }
            println!("{} {}", case.name, ready.items);
            continue;
        }
        let mut times = Vec::new();
        for _ in 0..args.runs {
            let started = Instant::now();
            evalbench_measured(&mut ready.run).map_err(|e| format!("{}: {e}", case.name))?;
            times.push(started.elapsed().as_secs_f64() * 1e9);
        }
        times.sort_by(f64::total_cmp);
        // Counts of items are far below 2^53.
        #[allow(clippy::cast_precision_loss)]
        let per_item = |ns: f64| ns / ready.items as f64;
        out.push(Measured {
            name: case.name,
            what: case.what,
            items: ready.items,
            median_ns: per_item(times[times.len() / 2]),
            fastest_ns: per_item(times[0]),
        });
    }
    Ok(out)
}

fn report(args: &Args, results: &[Measured]) -> Result<(), String> {
    println!("| Case | One item is | Items | ns per item (median) | ns per item (fastest) |");
    println!("| --- | --- | ---: | ---: | ---: |");
    for r in results {
        println!(
            "| `{}` | {} | {} | {:.1} | {:.1} |",
            r.name, r.what, r.items, r.median_ns, r.fastest_ns
        );
    }
    let Some(out) = &args.out else {
        return Ok(());
    };
    let cases: Vec<serde_json::Value> = results
        .iter()
        .map(|r| {
            serde_json::json!({
                "case": r.name,
                "items": r.items,
                "median_ns_per_item": r.median_ns,
                "fastest_ns_per_item": r.fastest_ns,
            })
        })
        .collect();
    let json = serde_json::json!({
        "scale": args.scale,
        "runs": args.runs,
        "machine": urdr_bench::machine::Machine::current().to_json(),
        "cases": cases,
    });
    std::fs::write(out, format!("{json:#}\n")).map_err(|e| format!("{}: {e}", out.display()))
}

fn run() -> Result<(), String> {
    let args = parse_args().map_err(|e| format!("{e}\n{USAGE}"))?;
    if args.list {
        for c in CASES {
            println!("{}", c.name);
        }
        return Ok(());
    }
    // Deep documents recurse in the evaluator, so the work runs on a
    // thread with the stack the server gives its query threads, and
    // which says what it has as they do: the limit on nested function
    // calls is then measured, at the cost the server pays for it.
    let worker = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            urdr_xq_exec::set_thread_stack(STACK);
            let results = measure(&args)?;
            if args.untimed.is_some() {
                Ok(())
            } else {
                report(&args, &results)
            }
        })
        .map_err(|e| e.to_string())?;
    worker
        .join()
        .map_err(|_| "the benchmark panicked".to_owned())?
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("urdr-evalbench: {e}");
            ExitCode::FAILURE
        }
    }
}
