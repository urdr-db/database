//! A query nested as deeply as the parser allows must be analyzed on a
//! thread with a small stack. The analysis walk recurses once per nesting
//! level, and a stack overflow aborts the whole process, so the stack a
//! level takes decides how deep a query (or the XQuery an XSLT stylesheet
//! compiles to) may nest before it brings its host down.
//!
//! Each shape is nested as deep as the parser accepts
//! (`urdr_xq_syntax::MAX_DEPTH`), then analyzed on a thread with
//! [`STACK`] bytes of stack: half of the 2 MiB that Rust and Tokio threads
//! get by default in a release build, and a quarter of the 16 MiB the
//! server gives its query threads in a debug build, which uses several
//! times more stack per level. The parser and the planner have the same
//! test (`urdr-xq-syntax/tests/nesting_stack.rs`,
//! `urdr-xq-plan/tests/nesting_stack.rs`).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xq_analyze::{NoModules, StaticContext, analyze};
use urdr_xq_syntax::{Language, ParseOptions, Version, parse};

const STACK: usize = if cfg!(debug_assertions) {
    4 << 20
} else {
    1 << 20
};

/// Stack for parsing, which is not what this test measures.
const ROOMY: usize = 256 << 20;

/// Nested shapes: (name, prefix, innermost, suffix) for one level.
const SHAPES: &[(&str, &str, &str, &str)] = &[
    ("parentheses", "(", "1", ")"),
    ("element constructors", "<a>{", "1", "}</a>"),
    ("computed elements", "element a { ", "1", " }"),
    ("computed attributes", "attribute a { ", "1", " }"),
    ("document nodes", "document { ", "1", " }"),
    ("function calls", "count(", "1", ")"),
    ("inline functions", "function() { ", "1", " }"),
    ("arrow calls", "", "1", " => count()"),
    ("arrays", "[", "1", "]"),
    ("maps", "map{1:", "1", "}"),
    ("predicates", "a[", "1", "]"),
    ("simple maps", "1 ! ", "1", ""),
    ("ordered blocks", "ordered {", "1", "}"),
    ("pragmas", "(# Q{http://example.org/}x #) { ", "1", " }"),
    (
        "Urdr pragmas",
        "(# Q{urn:urdr}construction strip #) { ",
        "1",
        " }",
    ),
    ("unary minus", "-", "1", ""),
    ("additions", "", "1", " + 1"),
    ("comparisons", "1 = (", "1", ")"),
    ("concatenations", "'a' || (", "1", ")"),
    ("casts", "xs:string(", "1", ") cast as xs:string"),
    ("conditionals", "if (1) then ", "1", " else 2"),
    ("for expressions", "for $x in 1 return ", "1", ""),
    ("let expressions", "let $x := 1 return ", "1", ""),
    ("let values", "let $x := (", "1", ") return $x"),
    (
        "where clauses",
        "for $x in 1 where $x = (",
        "1",
        ") return 1",
    ),
    (
        "order by clauses",
        "for $x in 1 order by (",
        "1",
        ") return 1",
    ),
    (
        "group by clauses",
        "for $x in 1 group by $k := (",
        "1",
        ") return 1",
    ),
    ("quantifiers", "some $x in 1 satisfies ", "1", ""),
    (
        "switches",
        "switch (1) case 1 return 1 default return ",
        "1",
        "",
    ),
    (
        "typeswitches",
        "typeswitch (1) case xs:string return 1 default return ",
        "1",
        "",
    ),
    ("try and catch", "try { ", "1", " } catch * { 2 }"),
    (
        "generated code",
        "let $x := <a>{ if (1) then try { count(",
        "1",
        ") } catch * { 2 } else 2 }</a> return $x",
    ),
];

fn nested(shape: usize, depth: usize) -> String {
    let (_, open, inner, close) = SHAPES[shape];
    format!("{}{inner}{}", open.repeat(depth), close.repeat(depth))
}

fn on_thread<T: Send + 'static>(stack: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(stack)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap()
}

/// The deepest nesting of a shape that the parser accepts.
fn deepest(shape: usize) -> usize {
    let name = SHAPES[shape].0;
    let parses = |depth: usize| match parse(&nested(shape, depth), ParseOptions::default()) {
        Ok(_) => true,
        Err(e) if e.to_string().contains("nested too deeply") => false,
        Err(e) => panic!("{name} at depth {depth}: {e}"),
    };
    assert!(parses(1), "{name}");
    assert!(!parses(1000), "{name}: no nesting limit reached");
    let (mut accepted, mut refused) = (1, 1000);
    while refused - accepted > 1 {
        let middle = usize::midpoint(accepted, refused);
        if parses(middle) {
            accepted = middle;
        } else {
            refused = middle;
        }
    }
    accepted
}

#[test]
fn deepest_accepted_nesting_is_analyzed_on_a_small_stack() {
    for (shape, (name, ..)) in SHAPES.iter().enumerate() {
        let (depth, mut module) = on_thread(ROOMY, move || {
            let depth = deepest(shape);
            let module = parse(&nested(shape, depth), ParseOptions::default()).unwrap();
            (depth, module)
        });
        assert!(depth >= 20, "{name}: only {depth} levels accepted");
        // An overflow here aborts the test process; the shape printed last
        // is the one that took too much stack.
        println!("{name}: analyzing {depth} levels");
        let analyzed = on_thread(STACK, move || {
            let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
            analyze(&mut module, &ctx, &NoModules)
        });
        analyzed.unwrap_or_else(|e| panic!("{name} at depth {depth}: {e}"));
    }
}
