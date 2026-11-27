//! How deeply function calls may nest. On a thread that has said how
//! much stack it has (`urdr_xq_exec::set_thread_stack`), as many levels
//! as fit in it: the evaluator measures the stack at each call and stops
//! the query with `urdr:LIMT0002` before it runs out, whatever one level
//! costs. On any other thread, the count of 200 there always was. Each
//! test runs on a thread whose stack is exactly as large as the thread
//! says, so a limit that came too late would abort the whole test
//! program.

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence, set_thread_stack};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

const MIB: usize = 1 << 20;

/// Runs `f` on a thread with `stack` bytes of stack that says nothing
/// about it.
fn on_thread<T: Send + 'static>(stack: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(stack)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap()
}

/// Runs `f` on a thread with `stack` bytes of stack that says so.
fn on_stated_thread<T: Send + 'static>(stack: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
    on_thread(stack, move || {
        set_thread_stack(stack);
        f()
    })
}

fn run(q: &str) -> Result<String, String> {
    run_with(q, &DynamicContext::default())
}

fn run_with(q: &str, dc: &DynamicContext) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).map_err(|e| format!("{e:?}"))?;
    let plan = lower(&module).map_err(|e| format!("{e:?}"))?;
    let seq = evaluate_to_sequence(&plan, dc).map_err(|e| e.code.to_string())?;
    Ok(serialize(&seq, &Params::for_method(Method::Text)).unwrap())
}

/// Functions that call themselves `N` levels deep, each by another road
/// through the evaluator: `(name, query, what it gives when it ends)`.
const RECURSIONS: &[(&str, &str, &str)] = &[
    (
        "plain",
        "declare function local:f($n) { if ($n = 0) then 0 else 1 + local:f($n - 1) }; local:f(N)",
        "N",
    ),
    (
        "typed",
        "declare function local:f($n as xs:integer) as xs:integer {
           if ($n = 0) then 0 else 1 + local:f($n - 1) }; local:f(N)",
        "N",
    ),
    (
        "in the content of a constructor",
        "declare function local:f($n) { <a>{ if ($n = 0) then () else local:f($n - 1) }</a> };
         count(local:f(N)/descendant-or-self::a) - 1",
        "N",
    ),
    (
        "in a constructor built apart",
        "declare function local:f($n) {
           let $x := <a>{ if ($n = 0) then () else local:f($n - 1) }</a> return $x };
         count(local:f(N)/descendant-or-self::a) - 1",
        "N",
    ),
    (
        "in a FLWOR expression",
        "declare function local:f($n) { if ($n = 0) then 0 else
           for $x in 1 let $y := local:f($n - 1) where $y ge 0 return $y + $x }; local:f(N)",
        "N",
    ),
    (
        "in a predicate",
        "declare function local:f($n) { if ($n = 0) then 0 else
           (1 to 2)[. = 1][local:f($n - 1) ge 0] - 1 }; local:f(N)",
        "0",
    ),
    (
        "in a path",
        "declare variable $d := <d><a/></d>;
         declare function local:f($n) { if ($n = 0) then 0 else $d/a/local:f($n - 1) };
         local:f(N)",
        "0",
    ),
    (
        "through for-each",
        "declare function local:f($n) { if ($n = 0) then 0 else
           for-each(1, function($x) { local:f($n - 1) }) }; local:f(N)",
        "0",
    ),
    (
        "through fold-left",
        "declare function local:f($n) { if ($n = 0) then 0 else
           fold-left(1, 0, function($a, $b) { local:f($n - 1) }) }; local:f(N)",
        "0",
    ),
    (
        "an inline function",
        "let $f := function($f, $n) { if ($n = 0) then 0 else 1 + $f($f, $n - 1) }
         return $f($f, N)",
        "N",
    ),
    (
        "in a map and an array",
        "declare function local:f($n) { if ($n = 0) then 0 else
           map { 'a': [local:f($n - 1)] }?a?1 }; local:f(N)",
        "0",
    ),
    (
        "in try",
        "declare function local:f($n) { if ($n = 0) then 0 else
           try { local:f($n - 1) } catch err:FOAR0001 { 0 } }; local:f(N)",
        "0",
    ),
    (
        "in a simple map",
        "declare function local:f($n) { if ($n = 0) then 0 else (1 ! local:f($n - 1)) };
         local:f(N)",
        "0",
    ),
    (
        "through sort",
        "declare function local:f($n) { if ($n = 0) then 0 else
           sort(1, (), function($x) { local:f($n - 1) }) - 1 }; local:f(N)",
        "0",
    ),
    (
        "in a switch and a built-in call",
        "declare function local:f($n) { switch ($n) case 0 return ''
           default return string-join((local:f($n - 1), '')) }; string-length(local:f(N))",
        "0",
    ),
    (
        "through apply",
        "declare function local:f($n) { if ($n = 0) then 0 else apply(local:f#1, [$n - 1]) };
         local:f(N)",
        "0",
    ),
    (
        "in the string of an element",
        "declare function local:f($n) { if ($n = 0) then '' else
           string(<a>{ local:f($n - 1) }</a>) }; string-length(local:f(N))",
        "0",
    ),
    (
        "in a typeswitch",
        "declare function local:f($n) { typeswitch ($n) case xs:string return 0
           default $d return if ($d = 0) then 0 else local:f($d - 1) }; local:f(N)",
        "0",
    ),
    (
        "in a quantifier",
        "declare function local:f($n) { if ($n = 0) then 0 else
           if (some $x in 1 satisfies local:f($n - 1) = 0) then 0 else 1 }; local:f(N)",
        "0",
    ),
    (
        "in a document node",
        "declare function local:f($n) {
           document { if ($n = 0) then () else <a>{ local:f($n - 1) }</a> } };
         count(local:f(N)//a)",
        "N",
    ),
    (
        "in a predicate of a step",
        "declare function local:f($n) { if ($n = 0) then 0 else
           <a/> ! self::a[local:f($n - 1) le 1] ! 1 }; local:f(N)",
        "1",
    ),
];

fn recursion(query: &str, n: usize) -> String {
    query.replace('N', &n.to_string())
}

/// The deepest `N` of `RECURSIONS[which]` that runs on this thread,
/// searched between 1 and a million.
fn deepest(which: usize) -> usize {
    deepest_under(which, &DynamicContext::default())
}

/// [`deepest`] for a run under `dc`.
fn deepest_under(which: usize, dc: &DynamicContext) -> usize {
    let (name, query, gives) = RECURSIONS[which];
    let runs = |n: usize| match run_with(&recursion(query, n), dc) {
        Ok(v) => {
            assert_eq!(v, gives.replace('N', &n.to_string()), "{name} at {n}");
            true
        }
        Err(e) => {
            assert_eq!(e, "LIMT0002", "{name} at {n}");
            false
        }
    };
    assert!(runs(1), "{name}: not one level");
    assert!(!runs(1_000_000), "{name}: no limit");
    let (mut ran, mut stopped) = (1, 1_000_000);
    while stopped - ran > 1 {
        let middle = usize::midpoint(ran, stopped);
        if runs(middle) {
            ran = middle;
        } else {
            stopped = middle;
        }
    }
    ran
}

#[test]
fn every_kind_of_recursion_stops_before_the_stack_runs_out() {
    // 16 MiB is what the server gives its query threads.
    for stack in [16 * MIB, 6 * MIB] {
        for (which, (name, ..)) in RECURSIONS.iter().enumerate() {
            let levels = on_stated_thread(stack, move || deepest(which));
            // What a level costs differs by kind and by build, but every
            // kind gets some levels.
            assert!(levels >= 4, "{name}: {levels} levels in {stack} bytes");
        }
    }
}

#[test]
fn calls_nest_as_deeply_as_the_stack_allows() {
    // More than the 200 of a thread that says nothing. A level of this
    // function takes about 19 KB in a debug build.
    let (_, query, _) = RECURSIONS[0];
    let q = recursion(query, 1000);
    assert_eq!(
        on_stated_thread(96 * MIB, move || run(&q)),
        Ok("1000".to_owned())
    );
    // And twice the stack gives about twice the levels.
    let small = on_stated_thread(16 * MIB, || deepest(0));
    let large = on_stated_thread(32 * MIB, || deepest(0));
    assert!(
        large > small + small / 2,
        "{small} levels in 16 MiB, {large} in 32 MiB"
    );
}

#[test]
fn prepared_bodies_nest_as_deeply_as_the_old_way() {
    // A function body run from its prepared steps hands the items of a
    // sequence on, so every step around the one that runs is on the
    // stack. That must not cost levels: each of these kinds of recursion
    // nests as deep as it did the old way, give or take a twentieth.
    for name in [
        "plain",
        "typed",
        "in the content of a constructor",
        "in a FLWOR expression",
        "in a simple map",
        "in try",
        "in a map and an array",
        "in a typeswitch",
        "in a quantifier",
        "in a document node",
        "in a predicate",
        "in a path",
        "in a predicate of a step",
    ] {
        let which = RECURSIONS
            .iter()
            .position(|(n, ..)| *n == name)
            .unwrap_or_else(|| panic!("no recursion {name}"));
        let old = on_stated_thread(16 * MIB, move || {
            deepest_under(
                which,
                &DynamicContext {
                    old_evaluation: true,
                    ..DynamicContext::default()
                },
            )
        });
        let new = on_stated_thread(16 * MIB, move || deepest(which));
        assert!(
            new * 20 >= old * 19,
            "{name}: {new} levels from prepared steps, {old} the old way"
        );
    }
}

#[test]
fn a_thread_that_says_nothing_has_the_count_of_200() {
    let (_, query, _) = RECURSIONS[0];
    // `local:f(N)` is N + 1 calls, one in another.
    // A dynamic context is made on the thread that runs the query.
    let at = move |n: usize, most: Option<usize>| {
        let q = recursion(query, n);
        on_thread(64 * MIB, move || {
            let dc = DynamicContext {
                max_call_depth: most,
                ..DynamicContext::default()
            };
            run_with(&q, &dc)
        })
    };
    assert_eq!(at(199, None), Ok("199".to_owned()));
    assert_eq!(at(200, None), Err("LIMT0002".to_owned()));
    // The host's own count, as before.
    let counted = Some;
    assert_eq!(at(49, counted(50)), Ok("49".to_owned()));
    assert_eq!(at(50, counted(50)), Err("LIMT0002".to_owned()));
    assert_eq!(at(400, counted(500)), Ok("400".to_owned()));
    // What another thread said is not said for this one.
    on_stated_thread(64 * MIB, || ());
    assert_eq!(at(200, None), Err("LIMT0002".to_owned()));
}

#[test]
fn a_count_applies_beside_the_measured_stack() {
    let (_, query, _) = RECURSIONS[0];
    let at = move |n: usize, most: usize| {
        let q = recursion(query, n);
        on_stated_thread(64 * MIB, move || {
            let dc = DynamicContext {
                max_call_depth: Some(most),
                ..DynamicContext::default()
            };
            run_with(&q, &dc)
        })
    };
    // The count stops what the stack would allow.
    assert_eq!(at(49, 50), Ok("49".to_owned()));
    assert_eq!(at(50, 50), Err("LIMT0002".to_owned()));
    // And the stack stops what the count would allow.
    let levels = on_stated_thread(16 * MIB, || deepest(0));
    let q = recursion(query, levels * 2);
    let beyond_the_stack = move || {
        let dc = DynamicContext {
            max_call_depth: Some(1_000_000),
            ..DynamicContext::default()
        };
        run_with(&q, &dc)
    };
    assert_eq!(
        on_stated_thread(16 * MIB, beyond_the_stack),
        Err("LIMT0002".to_owned())
    );
}

#[test]
fn a_small_stack_keeps_half_of_itself_free() {
    // Less than twice the reserve: half is for the calls. Runaway
    // recursion stops, and a few levels run.
    let stack = 3 * MIB;
    let small = on_stated_thread(stack, || deepest(0));
    assert!(small >= 4, "{small} levels in {stack} bytes");
    let larger = on_stated_thread(2 * stack, || deepest(0));
    assert!(larger > small, "{small} levels, then {larger}");
}

/// Calls `f` with about `bytes` more of the stack in use.
#[inline(never)]
fn below<T>(bytes: usize, f: &dyn Fn() -> T) -> T {
    let filler = std::hint::black_box([0u8; 4096]);
    let value = if bytes > filler.len() {
        below(bytes - filler.len(), f)
    } else {
        f()
    };
    std::hint::black_box(&filler);
    value
}

#[test]
fn a_run_started_far_down_the_stack_has_what_is_left() {
    // As when a query calls `fn:transform` and the stylesheet runs as a
    // run of its own inside it: it does not get the whole stack again.
    let stack = 32 * MIB;
    let from_the_top = on_stated_thread(stack, || deepest(0));
    // The first run of its thread, and one after a run from the top.
    let first = on_stated_thread(stack, || below(12 * MIB, &|| deepest(0)));
    let second = on_stated_thread(stack, || {
        deepest(0);
        below(12 * MIB, &|| deepest(0))
    });
    for inner in [first, second] {
        assert!(
            inner < from_the_top - from_the_top / 4,
            "{from_the_top} levels from the top, {inner} from 12 MiB down"
        );
        assert!(inner >= 4, "{inner} levels from 12 MiB down");
    }
}

#[test]
fn a_thread_that_speaks_late_is_measured_from_where_it_is_seen_highest() {
    // Said 8 MiB down the stack, and the query then runs from above
    // that: the stack in use is counted from the higher place, so the
    // 8 MiB are not given twice.
    let stack = 32 * MIB;
    let from_the_top = on_stated_thread(stack, || deepest(0));
    let late = on_thread(stack, move || {
        below(8 * MIB, &|| set_thread_stack(stack));
        deepest(0)
    });
    assert!(
        late <= from_the_top + from_the_top / 20,
        "{from_the_top} levels, {late} after speaking late"
    );
    assert!(late >= 4, "{late} levels after speaking late");
}

#[test]
fn a_thread_that_says_it_again_keeps_where_its_stack_begins() {
    // Said where the thread starts and again 12 MiB down, as by code
    // that cannot know the thread has spoken: the 12 MiB stay counted.
    let stack = 32 * MIB;
    let from_the_top = on_stated_thread(stack, || deepest(0));
    let again = on_stated_thread(stack, move || {
        below(12 * MIB, &|| {
            set_thread_stack(stack);
            deepest(0)
        })
    });
    assert!(
        again < from_the_top - from_the_top / 4,
        "{from_the_top} levels from the top, {again} after saying it again 12 MiB down"
    );
    assert!(again >= 4, "{again} levels after saying it again");
    // The size said last is the one that holds.
    let smaller = on_stated_thread(stack, move || {
        set_thread_stack(stack / 2);
        deepest(0)
    });
    assert!(
        smaller < from_the_top - from_the_top / 4,
        "{from_the_top} levels on {stack} bytes, {smaller} after saying half"
    );
}

#[test]
fn what_the_query_itself_nests_counts() {
    // The first call is far down the stack already: 300 conditionals,
    // one in another, take 6 MiB in a debug build.
    let depth = 300;
    let q = format!(
        "declare function local:f($n) {{ 1 + local:f($n + 1) }}; {}local:f(0){}",
        "if (1) then ".repeat(depth),
        " else 2".repeat(depth)
    );
    assert_eq!(
        on_stated_thread(16 * MIB, move || run(&q)),
        Err("LIMT0002".to_owned())
    );
}

#[test]
fn the_limit_is_not_caught() {
    let q = "declare function local:f($n) { 1 + local:f($n + 1) };
             try { local:f(0) } catch * { 'caught' }";
    assert_eq!(
        on_stated_thread(16 * MIB, move || run(q)),
        Err("LIMT0002".to_owned())
    );
}
