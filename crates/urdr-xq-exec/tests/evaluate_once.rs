//! Every expression evaluates its operands once (security report N1).
//!
//! A built-in call used to build its argument's iterator before deciding
//! whether it streams the argument, and then evaluated it again when it
//! did not. Function calls and conditionals run while the iterator is
//! built, so each nesting level doubled the work: a 120-byte query
//! recursing 40 levels deep through `sum(...)` ran for days.
//!
//! The tests nest a call twelve levels deep inside each wrapper and count
//! how often the innermost expression runs: once, not 4096 times.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use urdr_xdm::NodeHandle;
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{AvailableDocuments, DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

/// Counts the calls of `fn:doc-available`, the one side effect a query
/// can make visible to the host.
#[derive(Debug, Default)]
struct Counter(AtomicUsize);

impl AvailableDocuments for Counter {
    fn doc(&self, _uri: &str) -> Result<NodeHandle, DynamicError> {
        Err(DynamicError::w3c(
            "FODC0002",
            "no documents",
            urdr_xq_syntax::Span::default(),
        ))
    }

    fn doc_available(&self, _uri: &str) -> bool {
        self.0.fetch_add(1, Ordering::SeqCst);
        false
    }

    fn collection(&self, _uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        Ok(Vec::new())
    }

    fn uri_collection(&self, _uri: Option<&str>) -> Result<Vec<String>, DynamicError> {
        Ok(Vec::new())
    }
}

/// How often the innermost expression of `query` runs. The query's own
/// result, or error, does not matter here.
fn runs(query: &str) -> usize {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(query, &ctx, &NoModules).unwrap()).unwrap();
    let counter = Arc::new(Counter::default());
    let dc = DynamicContext {
        documents: Some(Arc::clone(&counter) as Arc<dyn AvailableDocuments>),
        ..DynamicContext::default()
    };
    let _ = evaluate_to_sequence(&plan, &dc);
    counter.0.load(Ordering::SeqCst)
}

/// `wrapper` with `X` replaced by a call one level down, nested 12 deep.
fn nested(wrapper: &str) -> String {
    let inner = wrapper.replace('X', "local:f($n - 1)");
    format!(
        "declare function local:f($n) {{ \
           if ($n = 0) then (if (doc-available('a')) then 1 else 0) else {inner} \
         }}; local:f(12)"
    )
}

#[test]
fn nested_calls_evaluate_their_argument_once() {
    for wrapper in [
        "sum(X)",
        "avg(X)",
        "max(X)",
        "min(X)",
        "count(X)",
        "exists(X)",
        "empty(X)",
        "head(X)",
        "tail(X)",
        "subsequence(X, 1)",
        "subsequence(X, 1, 1)",
        "reverse(X)",
        "data(X)",
        "string(X)",
        "number(X)",
        "boolean(X)",
        "abs(X)",
        "round(X)",
        "string-join(X ! string())",
        "distinct-values(X)",
        "zero-or-one(X)",
        "exactly-one(X)",
        "one-or-more(X)",
        "unordered(X)",
        "insert-before(X, 1, 0)",
        "remove(X, 9)",
        "index-of(X, 0)",
        "deep-equal(X, 0)",
        "for-each(1, function($x) { X })",
        "filter(X, function($x) { true() })",
        "fold-left(X, 0, function($a, $x) { $x })",
        "fold-right(X, 0, function($x, $a) { $x })",
        "for-each-pair(X, 1, function($a, $b) { $a })",
        "sort(X)",
        "sort(X, (), function($k) { $k })",
        "apply(function($x) { $x }, [X])",
        "array:for-each([X], function($x) { $x })?*",
        "map:for-each(map{1: X}, function($k, $v) { $v })",
        "(X)[1]",
        "X ! .",
        "(X) => sum()",
        "let $f := function($x) { $x } return $f(X)",
        "let $f := sum#1 return $f(X)",
        "sum(?)(X)",
        "X + 0",
        "X instance of xs:integer",
        "X cast as xs:integer",
        "for $i in X order by $i return $i",
        "for $i in X group by $g := $i return $g",
        "typeswitch (X) case xs:integer return 0 default return 0",
        "try { X } catch * { 0 }",
        "[X]?1",
        "string(<a>{X}</a>)",
        "sum((X, 0))",
        "sum(X, 0)",
    ] {
        assert_eq!(runs(&nested(wrapper)), 1, "{wrapper}");
    }
}

/// The query from the report: before the fix, n = 20 took five seconds
/// and each step doubled it.
#[test]
fn recursion_through_for_each_is_linear() {
    let query = "declare function local:f($n) { \
                   if ($n = 0) then (if (doc-available('a')) then 1 else 0) \
                   else sum(for-each(1, function($x) { local:f($n - 1) })) \
                 }; local:f(40)";
    // On the server's 16 MiB query-thread stack; a debug build needs
    // more than the test thread's default for 40 levels.
    let n = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(move || runs(query))
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(n, 1);
}
