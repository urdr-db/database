//! Where the evaluator needs the whole value of an operator and wants a
//! sequence of it (an argument of a declared function, the value of a
//! function body, a `let`, the body of `try`, the value of a map entry),
//! it no longer puts a value of no item or one into a list first
//! (performance review of 25 Nov 2026, finding Q4, stage 5). The values,
//! the conversions, the errors and what counts against the memory limit
//! must be what they were, for no item, one, two and more.

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, Interrupt, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn run_with(q: &str, dc: &DynamicContext) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).map_err(|e| format!("{e:?}"))?;
    let plan = lower(&module).map_err(|e| format!("{e:?}"))?;
    let seq = evaluate_to_sequence(&plan, dc).map_err(|e| e.code.to_string())?;
    Ok(serialize(&seq, &Params::for_method(Method::Text)).unwrap())
}

fn run(q: &str) -> Result<String, String> {
    run_with(q, &DynamicContext::default())
}

fn ok(q: &str) -> String {
    run(q).unwrap_or_else(|e| panic!("{q}: {e}"))
}

fn err(q: &str) -> String {
    match run(q) {
        Ok(v) => panic!("{q}: no error, but {v}"),
        Err(e) => e,
    }
}

/// A value of `n` integers, 1 to `n`, that comes as a stream: a filter
/// is not one of the operators that give their one item directly.
fn stream(n: usize) -> String {
    format!("(1 to 9)[. le {n}]")
}

/// `1 2 ... n`.
fn listed(n: usize) -> String {
    (1..=n).map(|i| i.to_string()).collect::<Vec<_>>().join(" ")
}

/// Where a whole value is wanted as a sequence; `{V}` is the value. Each
/// gives the value's items and then their number.
const PLACES: [&str; 9] = [
    // The value of a function body, without and with a declared type.
    "declare function local:f() { {V} }; (local:f(), count(local:f()))",
    "declare function local:f() as xs:integer* { {V} }; (local:f(), count(local:f()))",
    "declare function local:f() as item()* { {V} }; (local:f(), count(local:f()))",
    // An argument, without and with a declared type.
    "declare function local:g($s) { $s, count($s) }; local:g({V})",
    "declare function local:g($s as xs:integer*) { $s, count($s) }; local:g({V})",
    // A `let`, without and with a declared type.
    "let $x := {V} return ($x, count($x))",
    "let $x as xs:integer* := {V} return ($x, count($x))",
    // The body of `try`.
    "let $t := try { {V} } catch * { 'caught' } return ($t, count($t))",
    // The value of a map entry.
    "let $m := map { 'k': {V} } return ($m?k, count($m?k))",
];

#[test]
fn a_value_of_no_item_one_two_or_more_is_the_same_everywhere() {
    for place in PLACES {
        for n in [0, 1, 2, 3, 4, 5, 9] {
            let q = place.replace("{V}", &stream(n));
            let expected = format!("{} {n}", listed(n));
            assert_eq!(ok(&q), expected.trim_start(), "{q}");
        }
        // A value that is one item directly, and one from a variable.
        let q = place.replace("{V}", "7");
        assert_eq!(ok(&q), "7 1", "{q}");
        let q = format!(
            "declare variable $v := (4, 5); {}",
            place.replace("{V}", "$v")
        );
        assert_eq!(ok(&q), "4 5 2", "{q}");
    }
}

#[test]
fn nodes_keep_their_identity() {
    // The one node of the value is the node itself, not a copy.
    for place in [
        "declare function local:f($d) { $d/a[@n = 1] }; local:f($d) is $d/a[1]",
        "declare function local:g($s) { $s is $d/a[1] }; local:g($d/a[@n = 1])",
        "let $x := $d/a[@n = 1] return $x is $d/a[1]",
        "(try { $d/a[@n = 1] } catch * { () }) is $d/a[1]",
        "map { 'k': $d/a[@n = 1] }?k is $d/a[1]",
    ] {
        let q = format!("declare variable $d := <d><a n='1'/><a n='2'/></d>; {place}");
        assert_eq!(ok(&q), "true", "{q}");
    }
}

#[test]
fn the_declared_type_of_a_function_result_is_applied() {
    let f = |ty: &str, value: &str| {
        format!("declare function local:f() as {ty} {{ {value} }}; local:f()")
    };
    // How many items the type allows, for a value from a stream.
    for (ty, allowed) in [
        ("xs:integer", [false, true, false]),
        ("xs:integer?", [true, true, false]),
        ("xs:integer+", [false, true, true]),
        ("xs:integer*", [true, true, true]),
        ("empty-sequence()", [true, false, false]),
        ("item()", [false, true, false]),
        ("item()+", [false, true, true]),
    ] {
        for (n, allowed) in allowed.into_iter().enumerate() {
            let q = f(ty, &stream(n));
            if allowed {
                assert_eq!(ok(&q), listed(n), "{q}");
            } else {
                assert_eq!(err(&q), "XPTY0004", "{q}");
            }
        }
    }
    // One item that the conversion rules change: promoted, atomized,
    // cast from untyped.
    assert_eq!(
        ok(&format!(
            "{} instance of xs:double",
            f("xs:double", "(1 to 9)[. = 3]")
        )),
        "true"
    );
    assert_eq!(
        ok(&format!(
            "{} instance of xs:string",
            f("xs:string", "(<a>x</a>, <a>y</a>)[. = 'y']")
        )),
        "true"
    );
    assert_eq!(
        ok(&format!(
            "{} instance of xs:untypedAtomic",
            f("xs:anyAtomicType", "(<a>x</a>, <a>y</a>)[. = 'y']")
        )),
        "true"
    );
    assert_eq!(
        ok(&format!(
            "{} instance of xs:integer",
            f("xs:integer", "(<a>4</a>, <a>5</a>)[. = '5']")
        )),
        "true"
    );
    // One item of the wrong type.
    assert_eq!(err(&f("xs:string", "(1 to 9)[. = 3]")), "XPTY0004");
    assert_eq!(err(&f("element()", "(1 to 9)[. = 3]")), "XPTY0004");
    assert_eq!(
        err(&f("xs:integer", "(<a>x</a>, <a>y</a>)[. = 'y']")),
        "FORG0001"
    );
    // One item that is what the type says is given as it is.
    assert_eq!(
        ok("declare variable $d := <d><a/><b/></d>;
            declare function local:f() as element(b) { $d/*[2] }; local:f() is $d/b"),
        "true"
    );
}

#[test]
fn the_declared_type_of_a_let_is_checked() {
    let l = |ty: &str, n: usize| format!("let $x as {ty} := {} return $x", stream(n));
    for (ty, allowed) in [
        ("xs:integer", [false, true, false]),
        ("xs:integer?", [true, true, false]),
        ("xs:integer+", [false, true, true]),
        ("xs:string*", [true, false, false]),
    ] {
        for (n, allowed) in allowed.into_iter().enumerate() {
            let q = l(ty, n);
            if allowed {
                assert_eq!(ok(&q), listed(n), "{q}");
            } else {
                assert_eq!(err(&q), "XPTY0004", "{q}");
            }
        }
    }
}

#[test]
fn the_body_of_try_runs_whole_before_anything_is_given() {
    // An error after the first item, after the second, and in the first.
    for body in [
        "(1, error(xs:QName('local:e')))",
        "(1, 2, error(xs:QName('local:e')))",
        "(error(xs:QName('local:e')), 1)",
        "for $i in (1, 0) return 4 idiv $i",
        "for $i in (2, 1, 0) return 4 idiv $i",
    ] {
        let q = format!("try {{ {body} }} catch * {{ 'caught' }}");
        assert_eq!(ok(&q), "caught", "{q}");
        // Nothing of the body is given, even to one who asks for the
        // first item only.
        let q = format!("head(try {{ {body} }} catch * {{ 'caught' }})");
        assert_eq!(ok(&q), "caught", "{q}");
    }
    // No error: the body's items, however many.
    assert_eq!(ok("try { () } catch * { 'caught' }"), "");
    assert_eq!(ok("try { (1 to 9)[. = 3] } catch * { 'caught' }"), "3");
    assert_eq!(ok("try { (1 to 9)[. le 2] } catch * { 'caught' }"), "1 2");
    // An error of the one item itself.
    assert_eq!(
        ok("try { (1 to 9)[. = 3] idiv 0 } catch err:FOAR0001 { 'caught' }"),
        "caught"
    );
}

#[test]
fn errors_come_from_the_value_as_before() {
    for place in PLACES {
        // In the first item, in the second and in a later one.
        for value in [
            "(1 to 3) ! (4 idiv (. - 1))",
            "(1 to 3) ! (4 idiv (. - 2))",
            "(1 to 5) ! (4 idiv (. - 5))",
        ] {
            let q = place.replace("{V}", value);
            if place.contains("try") {
                assert_eq!(ok(&q), "caught 1", "{q}");
            } else {
                assert_eq!(err(&q), "FOAR0001", "{q}");
            }
        }
    }
}

#[test]
fn the_bounds_of_subsequence_are_one_number_each() {
    // The call the evaluator streams, and the same through a function
    // item, which takes the general road.
    for call in ["subsequence", "subsequence#2", "subsequence#3"] {
        let two = |start: &str| {
            if call == "subsequence#3" {
                format!("{call}((11 to 19), {start}, 100)")
            } else {
                format!("{call}((11 to 19), {start})")
            }
        };
        assert_eq!(ok(&two("(1 to 9)[. = 8]")), "18 19", "{call}");
        assert_eq!(err(&two("(1 to 9)[. le 0]")), "XPTY0004", "{call}");
        assert_eq!(err(&two("(1 to 9)[. le 2]")), "XPTY0004", "{call}");
    }
    assert_eq!(
        ok("subsequence((11 to 19), 2, (1 to 9)[. = 3])"),
        "12 13 14"
    );
    assert_eq!(
        err("subsequence((11 to 19), 2, (1 to 9)[. le 2])"),
        "XPTY0004"
    );
    assert_eq!(
        ok("count(subsequence((<a/>, <a/>, <a/>), (1 to 9)[. = 2]))"),
        "2"
    );
}

#[test]
fn values_count_against_the_memory_limit() {
    // A query over its limit stays stopped, so each run has its own.
    let limited = |q: &str| {
        let dc = DynamicContext {
            interrupt: Interrupt::with_memory_limit(None, None, Some(1 << 20)),
            ..DynamicContext::default()
        };
        run_with(q, &dc)
    };
    for place in PLACES {
        // Many items: over the limit while they are collected.
        let q = place.replace("{V}", "(1 to 300000)[. ge 0]");
        let q = match q.rsplit_once("; ") {
            Some((prolog, body)) => format!("{prolog}; count(({body}))"),
            None => format!("count(({q}))"),
        };
        assert!(run(&q).is_ok(), "{q}");
        assert_eq!(limited(&q), Err("LIMT0001".to_owned()), "{q}");
        // A few items under the limit pass.
        let q = place.replace("{V}", &stream(2));
        assert_eq!(limited(&q), Ok("1 2 2".to_owned()), "{q}");
        let q = place.replace("{V}", &stream(1));
        assert_eq!(limited(&q), Ok("1 1".to_owned()), "{q}");
    }
    // The error of the limit is not caught.
    assert_eq!(
        limited("try { (1 to 300000)[. ge 0] } catch * { 'caught' }"),
        Err("LIMT0001".to_owned())
    );
}
