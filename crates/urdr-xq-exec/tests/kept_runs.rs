//! A function item that runs a program's code can be called only where
//! its program is, which is the run that made it
//! (`function_items_of_another_run`). A host can keep a run that has
//! ended (`evaluate_kept`), and then its function items are called from
//! any run on any thread, inside the kept run: what `fn:transform`
//! returns with raw delivery, and the value of one static expression of a
//! stylesheet read by a later one (maintainer's decisions of 26 Nov 2026,
//! "Support it" and "Keep the ended run in memory").

use std::sync::Arc;

use urdr_xdm::{AtomicValue, Sequence, XdmMap};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{
    DynamicContext, DynamicError, Interrupt, KeptRun, StopReason, Transformer, VarName,
    evaluate_kept, evaluate_to_sequence,
};
use urdr_xq_plan::{Op, lower};
use urdr_xq_syntax::{Language, Version};

fn name(local: &str) -> VarName {
    VarName {
        namespace: "".into(),
        local: local.into(),
    }
}

fn plan(q: &str) -> Op {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).unwrap_or_else(|e| panic!("{q}: {e:?}"));
    lower(&module).unwrap_or_else(|e| panic!("{q}: {e:?}"))
}

/// What the query `q` gives, in a run that is kept.
fn keep_with(q: &str, dc: DynamicContext) -> (Sequence, KeptRun) {
    evaluate_kept(Arc::new(plan(q)), dc).unwrap_or_else(|e| panic!("{q}: {e:?}"))
}

fn keep(q: &str) -> (Sequence, KeptRun) {
    keep_with(q, DynamicContext::default())
}

/// A context with the variables `$f`, `$g` and so on bound to `values`.
fn with(values: &[(&str, &Sequence)]) -> DynamicContext {
    let mut dc = DynamicContext::default();
    for (local, value) in values {
        dc.variables.insert(name(local), (*value).clone());
    }
    dc
}

fn text(r: Result<Sequence, DynamicError>) -> Result<String, String> {
    match r {
        Ok(seq) => Ok(serialize(&seq, &Params::for_method(Method::Text)).unwrap()),
        Err(e) => Err(e.code.to_string()),
    }
}

/// The query `calling` in a run of its own, with `$f` bound to `f`.
fn call(f: &Sequence, calling: &str) -> Result<String, String> {
    text(evaluate_to_sequence(
        &plan(&format!("declare variable $f external; {calling}")),
        &with(&[("f", f)]),
    ))
}

/// A function of the calling query in the place the kept run's first
/// function has in its own program: it must never be the one called.
const MINE: &str = "declare function local:mine($x) { 'mine' };";

#[test]
fn a_declared_function_of_a_kept_run_is_called() {
    let made = "declare function local:g($x) { $x + 1 }; local:g#1";
    let calling = format!("{MINE} ($f(1), $f(41))");
    let (f, kept) = keep(made);
    assert_eq!(call(&f, &calling), Ok("2 42".into()));
    // As often as wanted, and from as many runs.
    assert_eq!(call(&f, &calling), Ok("2 42".into()));
    assert_eq!(
        call(&f, &format!("{MINE} for-each((1, 2, 3), $f)")),
        Ok("2 3 4".into())
    );
    // Once the run is let go, the call is refused as for any other run.
    drop(kept);
    assert_eq!(call(&f, &calling), Err("XPTY0004".into()));
    // A run that was not kept never was callable.
    let f = evaluate_to_sequence(&plan(made), &DynamicContext::default()).unwrap();
    assert_eq!(call(&f, &calling), Err("XPTY0004".into()));
}

#[test]
fn what_wraps_a_function_of_a_kept_run_is_called() {
    let prolog = "declare function local:g($x) { $x + 1 };
                  declare variable $v := 5;
                  declare function local:take($h as function(xs:integer) as xs:integer) { $h };";
    for (made, calling, expected) in [
        // A partial application.
        ("local:g(?)", "$f(1)", "2"),
        // A coerced item.
        ("local:take(local:g#1)", "$f(1)", "2"),
        // An inline function that needs its program: a function and a
        // global variable of it.
        ("function($x) { local:g($x) + $v }", "$f(1)", "7"),
        // An inline function around another, and a partial application
        // of one.
        (
            "let $h := function($x, $y) { local:g($x) + $y } return $h(?, 10)",
            "$f(1)",
            "12",
        ),
        // In a map and in an array.
        ("map { 'g': local:g#1 }", "$f?g(1)", "2"),
        ("[local:g#1, local:g(?)]", "$f?*!.(1)", "2 2"),
        // Given on to a function of the calling query, and to built-ins.
        (
            "local:g#1",
            "declare function local:apply($h, $x) { $h($x) }; local:apply($f, 1)",
            "2",
        ),
        (
            "local:g#1",
            "fold-left((1, 2), 0, function($a, $b) { $a + $f($b) })",
            "5",
        ),
        ("local:g#1", "apply($f, [1])", "2"),
    ] {
        let (f, kept) = keep(&format!("{prolog} {made}"));
        let calling = if calling.starts_with("declare") {
            calling.to_owned()
        } else {
            format!("{MINE} {calling}")
        };
        assert_eq!(call(&f, &calling), Ok(expected.into()), "{made}: {calling}");
        drop(kept);
        assert_eq!(
            call(&f, &calling),
            Err("XPTY0004".into()),
            "{made}: {calling}"
        );
    }
}

#[test]
fn the_call_runs_inside_the_kept_run() {
    // A global variable of the kept run is the one the run computed: the
    // node the function gives is the node the run returned.
    let (f, _kept) = keep(
        "declare variable $n := <n/>;
         declare function local:n() { $n };
         (local:n#0, $n)",
    );
    assert_eq!(
        call(&f, "($f[1]() is $f[2], $f[1]() is $f[1]())"),
        Ok("true true".into())
    );
    // One the run never read is computed at the first call, once.
    let (f, _kept) = keep(
        "declare variable $late := <late/>;
         declare function local:late() { $late };
         local:late#0",
    );
    assert_eq!(call(&f, "$f() is $f()"), Ok("true".into()));
    assert_eq!(call(&f, "name($f())"), Ok("late".into()));
    // Its functions call each other, and themselves.
    let (f, _kept) = keep(
        "declare function local:fact($n) { if ($n le 1) then 1 else $n * local:fact($n - 1) };
         declare function local:of($n) { local:fact($n) };
         local:of#1",
    );
    assert_eq!(call(&f, &format!("{MINE} $f(5)")), Ok("120".into()));
    // Its own dynamic context: an external variable of the kept run, not
    // the caller's of the same name.
    let seven = Sequence::one(AtomicValue::integer(7));
    let nine = Sequence::one(AtomicValue::integer(9));
    let (f, _kept) = keep_with(
        "declare variable $x external;
         declare function local:x() { $x };
         local:x#0",
        with(&[("x", &seven)]),
    );
    assert_eq!(
        text(evaluate_to_sequence(
            &plan("declare variable $f external; declare variable $x external; ($f(), $x)"),
            &with(&[("f", &f), ("x", &nine)]),
        )),
        Ok("7 9".into())
    );
    // Its own static context.
    let (f, _kept) = keep(
        "declare base-uri 'http://example.org/kept/';
         declare namespace p = 'urn:kept';
         declare function local:static() {
           (string(static-base-uri()), namespace-uri-from-QName(xs:QName('p:a')))
         };
         local:static#0",
    );
    assert_eq!(
        text(evaluate_to_sequence(
            &plan(
                "declare base-uri 'http://example.org/caller/';
                 declare namespace p = 'urn:caller';
                 declare variable $f external;
                 ($f(), string(static-base-uri()), namespace-uri-from-QName(xs:QName('p:a')))"
            ),
            &with(&[("f", &f)]),
        )),
        Ok("http://example.org/kept/ urn:kept http://example.org/caller/ urn:caller".into())
    );
}

/// A module for `fn:load-xquery-module`.
#[derive(Debug)]
struct Loaded(&'static str, &'static str);

impl urdr_xq_exec::ModuleSource for Loaded {
    fn resolve(&self, namespace: &str, _locations: &[String]) -> Vec<String> {
        if namespace == self.0 {
            vec![self.1.to_owned()]
        } else {
            Vec::new()
        }
    }
}

/// A kept run has as many programs as it had: the query, and each module
/// it loaded while it ran. A function of each is called in its own.
#[test]
fn a_function_of_a_module_the_kept_run_loaded_is_called_in_its_program() {
    let loading = DynamicContext {
        modules: Some(Arc::new(Loaded(
            "urn:m",
            "module namespace m = 'urn:m';
             declare variable $m:mark := 'm';
             declare function m:maker() { function($n) { m:make($n) } };
             declare function m:make($n) { concat($m:mark, $n) };",
        ))),
        ..DynamicContext::default()
    };
    let (f, kept) = keep_with(
        "declare variable $mark := 'q';
         declare function local:first($n) { concat($mark, $n) };
         let $m := load-xquery-module('urn:m')('functions')
         return ($m(QName('urn:m', 'make'))(1), local:first#1, $m(QName('urn:m', 'maker'))(0))",
        loading,
    );
    // The third makes an inline function when it is called, inside the
    // kept run: that one belongs to the module's program too.
    let calling = format!("{MINE} ($f[1](1), $f[2](2), $f[1](3), $f[3]()(4))");
    assert_eq!(call(&f, &calling), Ok("m1 q2 m3 m4".into()));
    drop(kept);
    assert_eq!(call(&f, &calling), Err("XPTY0004".into()));
}

/// An error raised inside a kept run is placed at the call: its own place
/// is one in the text of the query that made the function.
#[test]
fn an_error_of_a_kept_run_is_placed_at_the_call() {
    let padding = " ".repeat(500);
    let (f, _kept) = keep(&format!(
        "declare function local:no($x) {{ {padding} xs:integer('no') }}; local:no#1"
    ));
    let calling = "declare variable $f external; (1, $f(1))";
    let e = evaluate_to_sequence(&plan(calling), &with(&[("f", &f)])).unwrap_err();
    assert_eq!(e.code, "FORG0001");
    let at = calling.find("$f(1)").unwrap();
    assert!(
        (at..calling.len()).contains(&(e.span.start as usize)),
        "{:?} in {calling}",
        e.span
    );
    // It can be caught there.
    assert_eq!(
        call(&f, "try { $f(1) } catch err:FORG0001 { 'caught' }"),
        Ok("caught".into())
    );
}

#[test]
fn functions_of_kept_runs_and_of_the_caller_meet() {
    let (twice, _one) = keep("declare function local:twice($g, $x) { $g($g($x)) }; local:twice#2");
    let (inc, two) = keep("declare function local:inc($x) { $x + 1 }; local:inc#1");
    let run = |calling: &str| {
        text(evaluate_to_sequence(
            &plan(&format!(
                "declare variable $f external; declare variable $g external; {calling}"
            )),
            &with(&[("f", &twice), ("g", &inc)]),
        ))
    };
    // One kept run calls a function of another.
    assert_eq!(run("$f($g, 1)"), Ok("3".into()));
    // An inline function of the calling query that needs nothing of its
    // program is called inside the kept run.
    assert_eq!(run("$f(function($x) { $x * 10 }, 1)"), Ok("100".into()));
    // A declared function of the calling query is not: that run is
    // running and not kept, and the kept run cannot reach into it.
    assert_eq!(
        run("declare function local:mine($x) { $x }; $f(local:mine#1, 1)"),
        Err("XPTY0004".into())
    );
    // Nor a function of a kept run that has been let go.
    drop(two);
    assert_eq!(run("$f($g, 1)"), Err("XPTY0004".into()));
    assert_eq!(run("$f(function($x) { $x * 10 }, 1)"), Ok("100".into()));
}

/// `fn:transform` with raw delivery, by a processor that keeps the
/// stylesheet's run and hands it to the caller, and by one that does not.
#[derive(Debug)]
struct Raw {
    made_by: &'static str,
    keeps: bool,
}

impl Transformer for Raw {
    fn transform(
        &self,
        options: &XdmMap,
        base_uri: Option<&str>,
        interrupt: &Interrupt,
    ) -> Result<XdmMap, DynamicError> {
        self.transform_kept(options, base_uri, interrupt)
            .map(|(result, _)| result)
    }

    fn transform_kept(
        &self,
        _options: &XdmMap,
        _base_uri: Option<&str>,
        _interrupt: &Interrupt,
    ) -> Result<(XdmMap, Vec<KeptRun>), DynamicError> {
        let (output, kept) = keep(self.made_by);
        let mut result = XdmMap::new();
        result.insert(AtomicValue::string("output"), output);
        Ok((result, if self.keeps { vec![kept] } else { Vec::new() }))
    }
}

#[test]
fn what_a_transformation_returns_is_called_where_its_run_is_handed_over() {
    let context = |keeps: bool| DynamicContext {
        transformer: Some(Arc::new(Raw {
            made_by: "declare function local:g($x) { $x + 1 }; local:g#1",
            keeps,
        })),
        ..DynamicContext::default()
    };
    let calling = format!(
        "{MINE} let $g := transform(map {{ 'delivery-format': 'raw' }})?output
         return ($g(1), for-each((10, 20), $g))"
    );
    assert_eq!(
        text(evaluate_to_sequence(&plan(&calling), &context(true))),
        Ok("2 11 21".into())
    );
    assert_eq!(
        text(evaluate_to_sequence(&plan(&calling), &context(false))),
        Err("XPTY0004".into())
    );
    // Each transformation is a run of its own, and all are held.
    assert_eq!(
        text(evaluate_to_sequence(
            &plan(
                "let $gs := (1 to 3) ! transform(map { 'delivery-format': 'raw' })?output
                 return $gs ! .(1)"
            ),
            &context(true)
        )),
        Ok("2 2 2".into())
    );
    // `post-process` sees the function while it can be called.
    assert_eq!(
        text(evaluate_to_sequence(
            &plan(
                "transform(map {
                   'delivery-format': 'raw',
                   'post-process': function($key, $value) { $value(1) }
                 })?output"
            ),
            &context(true)
        )),
        Ok("2".into())
    );
}

/// The chain of a stylesheet's static expressions: expression A calls
/// `fn:transform`, whose run T made a function; A's value is that
/// function; expression B calls it. Keeping A keeps T.
#[test]
fn keeping_a_run_keeps_the_runs_handed_to_it() {
    let context = DynamicContext {
        transformer: Some(Arc::new(Raw {
            made_by: "declare variable $base := 100;
                      declare function local:g($x) { $x + $base };
                      local:g#1",
            keeps: true,
        })),
        ..DynamicContext::default()
    };
    let a = "transform(map { 'delivery-format': 'raw' })?output";
    let b = "$f(1)";
    let (f, kept) = keep_with(a, context.clone());
    assert_eq!(call(&f, b), Ok("101".into()));
    assert_eq!(call(&f, b), Ok("101".into()));
    drop(kept);
    assert_eq!(call(&f, b), Err("XPTY0004".into()));
    // A that is not kept lets T go when it ends.
    let f = evaluate_to_sequence(&plan(a), &context).unwrap();
    assert_eq!(call(&f, b), Err("XPTY0004".into()));
}

#[test]
fn nested_calls_are_counted_across_the_runs() {
    // A thread of a test says nothing about its stack, so the count of
    // 200 applies; 64 MiB hold that many levels in a debug build.
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(|| {
            let down = "declare function local:down($n) {
                          if ($n = 0) then 0 else 1 + local:down($n - 1)
                        };";
            let (f, _kept) = keep(&format!("{down} local:down#1"));
            assert_eq!(call(&f, "$f(150)"), Ok("150".into()));
            assert_eq!(call(&f, "$f(250)"), Err("LIMT0002".into()));
            // The count of the kept run is back where it was.
            assert_eq!(call(&f, "$f(150)"), Ok("150".into()));
            // The caller's levels count: 150 of its own and 100 inside.
            let from_deep = |inside: u32| {
                call(
                    &f,
                    &format!(
                        "declare function local:deep($n) {{
                           if ($n = 0) then $f({inside}) else local:deep($n - 1)
                         }};
                         local:deep(150)"
                    ),
                )
            };
            assert_eq!(from_deep(30), Ok("30".into()));
            assert_eq!(from_deep(100), Err("LIMT0002".into()));
            assert_eq!(from_deep(30), Ok("30".into()));
            // And they are the caller's: once it has returned, the kept
            // run has all of its own again.
            assert_eq!(call(&f, "$f(150)"), Ok("150".into()));
            // A function that never ends is stopped, and can be caught
            // by nothing.
            let (f, _kept) =
                keep("declare function local:on($n) { 1 + local:on($n + 1) }; local:on#1");
            assert_eq!(
                call(&f, "try { $f(1) } catch * { 'caught' }"),
                Err("LIMT0002".into())
            );
        })
        .unwrap()
        .join()
        .unwrap();
}

/// What `calling` gives on `threads` threads that start together, each in
/// a run of its own with `$f` bound to `f`.
fn call_at_once(f: &Sequence, calling: &str, threads: usize) -> Vec<Result<String, String>> {
    let start = std::sync::Barrier::new(threads);
    // A value goes to another thread in its sent form, and is read there
    // as a value of that thread.
    let f = &f.to_sent();
    std::thread::scope(|scope| {
        let all: Vec<_> = (0..threads)
            .map(|_| {
                // 64 MiB hold the 200 levels a thread of a test may nest
                // its calls, in a debug build.
                std::thread::Builder::new()
                    .stack_size(64 << 20)
                    .spawn_scoped(scope, || {
                        start.wait();
                        call(&f.to_local(), calling)
                    })
                    .unwrap()
            })
            .collect();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    })
}

#[test]
fn a_kept_run_is_called_from_any_thread() {
    fn shared<T: Send + Sync>() {}
    shared::<KeptRun>();
    let (f, kept) = keep(
        "declare variable $base := 100;
         declare function local:g($x) { $x + $base };
         local:g#1",
    );
    assert_eq!(call(&f, "$f(1)"), Ok("101".into()));
    for answer in call_at_once(&f, "sum((1 to 50) ! $f(.))", 4) {
        assert_eq!(answer, Ok("6275".into()));
    }
    assert_eq!(call(&f, "$f(2)"), Ok("102".into()));
    // The run may be let go on another thread than the one that kept it,
    // and then no thread reaches it, also not one that has called it.
    std::thread::spawn(move || drop(kept)).join().unwrap();
    assert_eq!(call(&f, "$f(1)"), Err("XPTY0004".into()));
    for answer in call_at_once(&f, "$f(1)", 2) {
        assert_eq!(answer, Err("XPTY0004".into()));
    }
}

/// A function item that closed over values goes to another thread with
/// them: the sequence, the map and the function it holds are values of
/// the thread that calls it (decision `values-per-thread`).
#[test]
fn an_inline_function_is_called_with_what_it_closed_over_on_any_thread() {
    let (f, _kept) = keep(
        "declare variable $base := (1 to 100);
         let $xs := (1 to 300)
         let $m := map { 'a': $xs, 'b': [ $xs, 'x' ] }
         let $g := function($i) { $xs[$i] + count($m?a) + count($m?b?1) + count($base) }
         return (function($i) { $g($i) + $g(1) }, $g(?), $m)",
    );
    let calling = "$f[1](5), $f[2](7), count($f[3]?a), $f[3]?b?2";
    let own = call(&f, calling);
    assert_eq!(own, Ok("1406 707 300 x".into()));
    for answer in call_at_once(&f, calling, 4) {
        assert_eq!(answer, own);
    }
}

/// A variable of a kept run that no one has read yet is computed by the
/// thread that reads it first, and has that one value for every thread:
/// the node it builds is the same node wherever it is asked for.
#[test]
fn a_variable_of_a_kept_run_has_one_value_for_every_thread() {
    for _ in 0..40 {
        let (f, _kept) = keep(
            "declare variable $made := <made>{(1 to 200) ! <m/>}</made>;
             declare function local:made() { $made };
             local:made#0",
        );
        let ids = call_at_once(&f, "generate-id($f()) || ' ' || count($f()/m)", 4);
        let first = ids[0].clone().unwrap();
        assert!(first.ends_with(" 200"), "{first}");
        for id in &ids {
            assert_eq!(id.as_ref(), Ok(&first));
        }
        // And for the thread that kept the run, which reads it last.
        assert_eq!(
            call(&f, "generate-id($f()) || ' ' || count($f()/m)"),
            Ok(first)
        );
    }
}

/// The same for what a `memo` function has returned: the first result
/// kept for its arguments is the one every thread gets.
#[test]
fn a_memo_function_of_a_kept_run_has_one_result_for_every_thread() {
    for _ in 0..40 {
        let (f, _kept) = keep(
            "declare %Q{urn:urdr:internal}memo function local:made($n) {
               <made>{(1 to $n) ! <m/>}</made>
             };
             local:made#1",
        );
        let ids = call_at_once(&f, "generate-id($f(200)) || ' ' || count($f(200)/m)", 4);
        let first = ids[0].clone().unwrap();
        assert!(first.ends_with(" 200"), "{first}");
        for id in &ids {
            assert_eq!(id.as_ref(), Ok(&first));
        }
        assert_eq!(
            call(&f, "generate-id($f(200)) || ' ' || count($f(200)/m)"),
            Ok(first)
        );
        // Other arguments, another result.
        assert_ne!(
            call(&f, "generate-id($f(3))"),
            call(&f, "generate-id($f(200))")
        );
    }
}

/// Nested calls are counted for each thread: four threads that are each
/// 150 levels deep in a kept run are within the 200 a thread may nest,
/// which they would not be if they counted together.
#[test]
fn threads_in_a_kept_run_count_their_calls_apart() {
    let (f, _kept) = keep(
        "declare function local:down($n) { if ($n = 0) then 0 else 1 + local:down($n - 1) };
         local:down#1",
    );
    for answer in call_at_once(&f, "sum((1 to 20) ! $f(150))", 4) {
        assert_eq!(answer, Ok("3000".into()));
    }
    for answer in call_at_once(&f, "$f(250)", 4) {
        assert_eq!(answer, Err("LIMT0002".into()));
    }
}

#[test]
fn the_caller_s_stop_signal_stops_a_call_into_a_kept_run() {
    let (f, _kept) =
        keep("declare function local:long($n) { sum((1 to $n) ! (. mod 7)) }; local:long#1");
    let dc = with(&[("f", &f)]);
    dc.interrupt.stop(StopReason::Cancelled);
    assert_eq!(
        text(evaluate_to_sequence(
            &plan("declare variable $f external; $f(1000)"),
            &dc
        )),
        Err("CANC0001".into())
    );
    assert_eq!(call(&f, "$f(10)"), Ok("27".into()));
}

/// A run that fails is not kept, and keeps nothing.
#[test]
fn a_run_that_fails_is_not_kept() {
    let e = evaluate_kept(
        Arc::new(plan(
            "declare function local:g($x) { $x }; (local:g#1, error())",
        )),
        DynamicContext::default(),
    )
    .unwrap_err();
    assert_eq!(e.code, "FOER0000");
}

/// An inline function of a run that is gone runs in the caller's
/// program, with tables of its own for what the caller's run keeps by
/// operator: its filters and its uses of `last()` give the right answers
/// call after call, and so do the caller's own.
#[test]
fn an_inline_function_of_a_run_that_is_gone_keeps_to_itself() {
    let last = evaluate_to_sequence(
        &plan("function($s) { $s[last()], $s[position() = last() - 1] }"),
        &DynamicContext::default(),
    )
    .unwrap();
    let keyed = evaluate_to_sequence(
        &plan("function($s, $k) { $s[@k = $k]/string(@v) }"),
        &DynamicContext::default(),
    )
    .unwrap();
    assert_eq!(
        text(evaluate_to_sequence(
            &plan(
                "declare variable $f external; declare variable $g external;
                 let $rows := (1 to 40) ! <r k='{. mod 4}' v='{.}'/>
                 return (
                   for $i in 1 to 3 return $f((1 to $i + 2)),
                   for $i in 1 to 3 return string-join($g($rows, $i), '+')[$i lt 3],
                   ($rows[@k = 3]/string(@v))[last()],
                   (1 to 5)[last()]
                 )"
            ),
            &with(&[("f", &last), ("g", &keyed)])
        )),
        Ok("3 2 4 3 5 4 1+5+9+13+17+21+25+29+33+37 2+6+10+14+18+22+26+30+34+38 39 5".into())
    );
}
