//! A query nested as deeply as the parser allows must parse on a thread
//! with a small stack. A stack overflow aborts the whole process, so a
//! server could be brought down by one short query (security baseline
//! finding H1).
//!
//! Each shape is nested one level deeper at a time until the parser
//! refuses it with "nested too deeply"; every attempt runs on a thread
//! with 2 MiB of stack, the default for Rust and Tokio threads, in a
//! release build. Debug builds use several times more stack per level, so
//! there the thread gets 16 MiB, what the server gives its query threads.

use urdr_xq_syntax::{ParseOptions, parse};

const STACK: usize = if cfg!(debug_assertions) {
    16 << 20
} else {
    2 << 20
};

/// Nested shapes: (name, prefix, innermost, suffix) for one level.
const SHAPES: &[(&str, &str, &str, &str)] = &[
    ("parentheses", "(", "1", ")"),
    ("element constructors", "<a>{", "1", "}</a>"),
    ("function calls", "f(", "1", ")"),
    ("arrays", "[", "1", "]"),
    ("predicates", "a[", "1", "]"),
    ("maps", "map{1:", "1", "}"),
    ("ordered blocks", "ordered {", "1", "}"),
    ("unary minus", "-", "1", ""),
    ("conditionals", "if (1) then ", "1", " else 2"),
    ("FLWOR expressions", "for $x in 1 return ", "1", ""),
    ("additions", "", "1", " + 1"),
];

/// Parses `query` on a fresh thread with [`STACK`] bytes of stack and
/// returns whether it parsed, or the error message.
fn parse_on_small_stack(query: String) -> Result<(), String> {
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            parse(&query, ParseOptions::default())
                .map(drop)
                .map_err(|e| e.to_string())
        })
        .expect("spawn")
        .join()
        .expect("parser thread panicked")
}

#[test]
fn deepest_accepted_nesting_fits_a_small_stack() {
    for (name, open, inner, close) in SHAPES {
        let mut accepted = 0;
        for depth in 1..=1000 {
            let query = format!("{}{inner}{}", open.repeat(depth), close.repeat(depth));
            match parse_on_small_stack(query) {
                Ok(()) => accepted = depth,
                Err(e) if e.contains("nested too deeply") => break,
                Err(e) => panic!("{name} at depth {depth}: {e}"),
            }
        }
        assert!(accepted >= 20, "{name}: only {accepted} levels accepted");
        assert!(accepted < 1000, "{name}: no nesting limit reached");
    }
}

#[test]
fn far_too_deep_nesting_is_refused_not_overflowed() {
    for (name, open, inner, close) in SHAPES {
        let query = format!("{}{inner}{}", open.repeat(100_000), close.repeat(100_000));
        let e = parse_on_small_stack(query).expect_err(name);
        assert!(e.contains("nested too deeply"), "{name}: {e}");
    }
}
