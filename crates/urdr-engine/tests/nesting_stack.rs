//! A query nested as deeply as the parser allows must run, through
//! analysis, evaluation and serialization, on a thread with a small stack
//! without overflowing it: an overflow aborts the whole process (security
//! baseline finding H1). Release builds get 2 MiB, the default for Rust
//! and Tokio threads; debug builds use more stack per level, so they get
//! 16 MiB, what the server gives its query threads.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;

use urdr_engine::{AccessControl, CancelToken, Engine, QueryRequest, ScramCredential};

const STACK: usize = if cfg!(debug_assertions) {
    16 << 20
} else {
    2 << 20
};

/// Nested shapes the evaluator supports so far: (name, prefix, innermost,
/// suffix). Add constructors, calls and the rest as the evaluator learns
/// them; `urdr-xq-syntax/tests/nesting_stack.rs` covers them for parsing.
const SHAPES: &[(&str, &str, &str, &str)] = &[
    ("parentheses", "(", "1", ")"),
    ("sequences", "(1, ", "1", ")"),
    ("predicates", "(1)[", "1", "]"),
];

#[test]
fn deepest_accepted_queries_run_on_a_small_stack() {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("correct horse", 4096).unwrap();
    let engine = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let session = Arc::new(engine.session("admin"));
    for (name, open, inner, close) in SHAPES {
        let mut accepted = 0;
        for depth in 1..=1000 {
            let query = format!("{}{inner}{}", open.repeat(depth), close.repeat(depth));
            let session = Arc::clone(&session);
            let outcome = std::thread::Builder::new()
                .stack_size(STACK)
                .spawn(move || {
                    let request = QueryRequest {
                        query,
                        ..QueryRequest::default()
                    };
                    session
                        .execute(&request, &CancelToken::new())
                        .and_then(|items| items.collect::<Result<Vec<_>, _>>())
                        .map(drop)
                        .map_err(|e| e.to_string())
                })
                .unwrap()
                .join()
                .unwrap();
            match outcome {
                Ok(()) => accepted = depth,
                Err(e) if e.contains("nested too deeply") => break,
                Err(e) => panic!("{name} at depth {depth}: {e}"),
            }
        }
        assert!(accepted >= 20, "{name}: only {accepted} levels accepted");
    }
}
