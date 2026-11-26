//! A call of a declared function computes an argument and a body that are
//! one value without a stream of items, passes a single value of the
//! declared type without converting it, and a condition reads a type
//! test, a conditional and `exists`/`empty` of a variable directly
//! (performance review of 25 Nov 2026, finding Q4, stage 3). The answers
//! and the errors must not depend on the shape of the call, so each case
//! here is asked in a shape the direct path takes and in one it leaves to
//! the general path.

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, Interrupt, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn run_with(q: &str, dc: &DynamicContext) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).map_err(|e| e.code().to_string())?;
    let plan = lower(&module).map_err(|e| format!("{e:?}"))?;
    let seq = evaluate_to_sequence(&plan, dc).map_err(|e| e.code.to_string())?;
    Ok(serialize(&seq, &Params::for_method(Method::Text)).unwrap())
}

fn run(q: &str) -> Result<String, String> {
    run_with(q, &DynamicContext::default())
}

/// What `( $x, () )[position() < 9]` does to an expression: the same
/// items, in a shape that is evaluated as a stream.
fn streamed(e: &str) -> String {
    format!("(({e}), ())[position() < 9]")
}

/// The answer of a function with this signature and body, called with
/// `arg`; asked with the body and the argument as they are (direct) and
/// with each as a stream (general). All four must agree.
fn call(signature: &str, body: &str, arg: &str) -> Result<String, String> {
    let ask = |body: &str, arg: &str| {
        run(&format!(
            "declare function local:f{signature} {{ {body} }}; local:f({arg})"
        ))
    };
    let direct = ask(body, arg);
    for (b, a) in [
        (streamed(body), arg.to_owned()),
        (body.to_owned(), streamed(arg)),
        (streamed(body), streamed(arg)),
    ] {
        assert_eq!(
            direct,
            ask(&b, &a),
            "local:f{signature} {{ {body} }} with {arg}"
        );
    }
    direct
}

fn ok(signature: &str, body: &str, arg: &str) -> String {
    call(signature, body, arg).unwrap_or_else(|e| panic!("{signature} {body} {arg}: {e}"))
}

fn err(signature: &str, body: &str, arg: &str) -> String {
    match call(signature, body, arg) {
        Ok(v) => panic!("{signature} {body} {arg}: no error, but {v}"),
        Err(e) => e,
    }
}

#[test]
fn a_body_of_one_value_gives_what_a_stream_gives() {
    assert_eq!(ok("($x)", "$x + 1", "1"), "2");
    assert_eq!(ok("($x)", "$x", "1"), "1");
    assert_eq!(ok("($x)", "-$x", "1"), "-1");
    assert_eq!(ok("($x)", "()", "1"), "");
    assert_eq!(ok("($x)", "'k'", "1"), "k");
    assert_eq!(ok("($x)", "$x", "(1, 2, 3)"), "1 2 3");
    assert_eq!(ok("($x)", "$x", "()"), "");
    assert_eq!(ok("($x)", "$x + 1", "()"), "");
    assert_eq!(ok("($x)", "count($x)", "(1, 2, 3)"), "3");
    assert_eq!(ok("($x)", "name($x)", "<a/>"), "a");
    // An error of the body is the body's.
    assert_eq!(err("($x)", "$x + 1", "'a'"), "XPTY0004");
    assert_eq!(err("($x)", "$x + 1", "(1, 2)"), "XPTY0004");
    assert_eq!(err("($x)", "$x idiv 0", "1"), "FOAR0001");
}

#[test]
fn a_declared_result_type_is_applied_to_one_value_as_to_many() {
    assert_eq!(ok("($x) as xs:integer", "$x + 1", "1"), "2");
    assert_eq!(ok("($x) as xs:integer?", "$x + 1", "()"), "");
    assert_eq!(ok("($x) as xs:integer*", "$x + 1", "1"), "2");
    assert_eq!(ok("($x) as item()", "$x", "<a>b</a>"), "b");
    assert_eq!(ok("($x) as node()", "$x", "<a>b</a>"), "b");
    assert_eq!(ok("($x) as xs:numeric", "$x", "1.5"), "1.5");
    assert_eq!(ok("($x) as empty-sequence()", "()", "1"), "");
    // Promoted, cast or atomized by the function conversion rules.
    assert_eq!(
        run("declare function local:f($x) as xs:double { $x + 1 }; \
             local:f(1) instance of xs:double")
        .unwrap(),
        "true"
    );
    assert_eq!(
        run("declare function local:f($x) as xs:double { $x }; \
             local:f(xs:untypedAtomic('3')) instance of xs:double")
        .unwrap(),
        "true"
    );
    assert_eq!(ok("($x) as xs:integer", "$x", "<a>3</a>"), "3");
    assert_eq!(ok("($x) as xs:string", "$x", "xs:anyURI('u')"), "u");
    assert_eq!(ok("($x) as xs:decimal", "$x", "xs:short(3)"), "3");
    // What does not fit is an error, with one value as with a stream.
    assert_eq!(err("($x) as xs:string", "$x + 1", "1"), "XPTY0004");
    assert_eq!(err("($x) as xs:integer", "$x", "()"), "XPTY0004");
    assert_eq!(err("($x) as xs:integer", "$x", "(1, 2)"), "XPTY0004");
    assert_eq!(err("($x) as empty-sequence()", "$x", "1"), "XPTY0004");
    assert_eq!(err("($x) as node()", "$x", "1"), "XPTY0004");
    assert_eq!(err("($x) as xs:integer", "$x", "'a'"), "XPTY0004");
    assert_eq!(err("($x) as xs:integer", "$x", "<a>a</a>"), "FORG0001");
    assert_eq!(err("($x) as xs:QName", "$x", "<a>a</a>"), "XPTY0117");
}

#[test]
fn a_typed_parameter_takes_one_value_as_it_takes_many() {
    assert_eq!(ok("($x as xs:integer)", "$x + 1", "1"), "2");
    assert_eq!(ok("($x as xs:integer)", "$x + 1", "xs:short(1)"), "2");
    assert_eq!(ok("($x as xs:integer?)", "$x + 1", "()"), "");
    assert_eq!(ok("($x as xs:integer*)", "count($x)", "(1, 2)"), "2");
    assert_eq!(ok("($x as xs:integer+)", "count($x)", "1"), "1");
    assert_eq!(ok("($x as xs:numeric)", "$x + 1", "1.5"), "2.5");
    assert_eq!(ok("($x as xs:anyAtomicType)", "$x", "'s'"), "s");
    assert_eq!(ok("($x as item())", "$x", "'s'"), "s");
    assert_eq!(ok("($x as node())", "name($x)", "<a/>"), "a");
    assert_eq!(ok("($x as element(a))", "name($x)", "<a/>"), "a");
    assert_eq!(ok("($x as map(*))", "$x?k", "map { 'k': 1 }"), "1");
    assert_eq!(ok("($x as function(*))", "$x(2)", "abs#1"), "2");
    assert_eq!(
        ok(
            "($x as function(xs:integer) as xs:integer)",
            "$x(2)",
            "function($i as xs:integer) as xs:integer { $i + 1 }"
        ),
        "3"
    );
    // Atomized, cast or promoted by the function conversion rules: the
    // body sees the converted value.
    assert_eq!(ok("($x as xs:integer)", "$x + 1", "<a>1</a>"), "2");
    assert_eq!(
        ok(
            "($x as xs:integer)",
            "$x instance of xs:integer",
            "<a>1</a>"
        ),
        "true"
    );
    assert_eq!(
        ok("($x as xs:double)", "$x instance of xs:double", "1"),
        "true"
    );
    assert_eq!(
        ok("($x as xs:double)", "$x instance of xs:double", "1e0"),
        "true"
    );
    assert_eq!(
        ok(
            "($x as xs:double)",
            "$x instance of xs:double",
            "xs:untypedAtomic('1')"
        ),
        "true"
    );
    assert_eq!(
        ok(
            "($x as xs:numeric)",
            "$x instance of xs:double",
            "xs:untypedAtomic('1')"
        ),
        "true"
    );
    assert_eq!(
        ok("($x as xs:numeric)", "$x instance of xs:integer", "1"),
        "true"
    );
    assert_eq!(
        ok(
            "($x as xs:string)",
            "$x instance of xs:string",
            "xs:anyURI('u')"
        ),
        "true"
    );
    assert_eq!(
        ok("($x as xs:string)", "$x instance of xs:string", "<a>u</a>"),
        "true"
    );
    assert_eq!(
        ok(
            "($x as xs:decimal)",
            "$x instance of xs:short",
            "xs:short(1)"
        ),
        "true"
    );
    // What does not fit is an error.
    assert_eq!(err("($x as xs:integer)", "$x", "'a'"), "XPTY0004");
    assert_eq!(err("($x as xs:integer)", "$x", "1.5"), "XPTY0004");
    assert_eq!(err("($x as xs:integer)", "$x", "()"), "XPTY0004");
    assert_eq!(err("($x as xs:integer)", "$x", "(1, 2)"), "XPTY0004");
    assert_eq!(err("($x as xs:integer)", "$x", "<a>a</a>"), "FORG0001");
    assert_eq!(err("($x as xs:numeric)", "$x", "'a'"), "XPTY0004");
    assert_eq!(err("($x as node())", "$x", "1"), "XPTY0004");
    assert_eq!(err("($x as element(b))", "$x", "<a/>"), "XPTY0004");
    assert_eq!(err("($x as xs:QName)", "$x", "<a>a</a>"), "XPTY0117");
    assert_eq!(err("($x as empty-sequence())", "1", "1"), "XPTY0004");
}

#[test]
fn an_argument_is_computed_once_and_before_the_body() {
    // The argument's error, not the body's.
    assert_eq!(
        err("($x)", "error(xs:QName('local:body'))", "1 idiv 0"),
        "FOAR0001"
    );
    // An unused argument is still computed.
    assert_eq!(err("($x)", "1", "1 idiv 0"), "FOAR0001");
    // Several arguments, in order.
    assert_eq!(
        run("declare function local:f($a, $b) { $a - $b }; \
             for $i in 1 to 3 return local:f($i * 10, $i)")
        .unwrap(),
        "9 18 27"
    );
    assert_eq!(
        run("declare function local:f($a, $b) { $a }; local:f(1 idiv 0, error())").unwrap_err(),
        "FOAR0001"
    );
    // Nodes keep their identity through a call.
    assert_eq!(
        run("declare function local:f($n) { $n }; let $a := <a/> return local:f($a) is $a")
            .unwrap(),
        "true"
    );
    // A new node per call.
    assert_eq!(
        run("declare function local:f() { <a/> }; local:f() is local:f()").unwrap(),
        "false"
    );
}

#[test]
fn recursion_ends_at_the_same_depth() {
    let q = "declare function local:f($n) { if ($n = 0) then 0 else local:f($n - 1) + 1 }; ";
    assert_eq!(run(&format!("{q} local:f(12)")).unwrap(), "12");
    let shallow = DynamicContext {
        max_call_depth: Some(10),
        ..DynamicContext::default()
    };
    assert_eq!(run_with(&format!("{q} local:f(9)"), &shallow).unwrap(), "9");
    assert_eq!(
        run_with(&format!("{q} local:f(10)"), &shallow).unwrap_err(),
        "LIMT0002"
    );
    // A body of one value that calls itself: the same limit.
    let q = "declare function local:g($n) { $n + (if ($n = 0) then 0 else local:g($n - 1)) }; ";
    assert_eq!(
        run_with(&format!("{q} local:g(9)"), &shallow).unwrap(),
        "45"
    );
    assert_eq!(
        run_with(&format!("{q} local:g(10)"), &shallow).unwrap_err(),
        "LIMT0002"
    );
}

#[test]
fn a_result_of_one_value_counts_against_the_memory_limit() {
    let limited = |bytes: usize| DynamicContext {
        interrupt: Interrupt::with_memory_limit(None, None, Some(bytes)),
        ..DynamicContext::default()
    };
    for q in [
        "declare function local:f($x) { $x + 1 }; local:f(1)",
        "declare function local:f($x) { ($x + 1, ())[1] }; local:f(1)",
        "declare function local:f($x) { 2 }; local:f(1 + 1)",
        "declare function local:f($x) { 2 }; local:f((1 + 1, ())[1])",
    ] {
        assert_eq!(run_with(q, &limited(1 << 20)).unwrap(), "2", "{q}");
        assert_eq!(run_with(q, &limited(8)).unwrap_err(), "LIMT0001", "{q}");
    }
}

/// A function whose results are kept (`%Q{urn:urdr:internal}memo`):
/// equal calls give the same nodes.
const MEMO: &str = "declare %Q{urn:urdr:internal}memo function local:m";

#[test]
fn a_memo_function_keeps_one_result_for_equal_arguments() {
    let same = |params: &str, body: &str, a: &str, b: &str| {
        run(&format!(
            "{MEMO}({params}) {{ {body} }}; local:m({a}) is local:m({b})"
        ))
        .unwrap()
    };
    assert_eq!(same("$a", "<r/>", "1", "1"), "true");
    assert_eq!(same("$a", "<r/>", "1", "2"), "false");
    assert_eq!(same("$a", "<r/>", "1", "1.0"), "false");
    assert_eq!(same("$a", "<r/>", "1", "'1'"), "false");
    assert_eq!(same("$a", "<r/>", "()", "()"), "true");
    assert_eq!(same("$a", "<r/>", "(1, 2)", "(1, 2)"), "true");
    assert_eq!(same("$a", "<r/>", "(1, 2)", "(2, 1)"), "false");
    // Where one argument ends and the next begins is part of the call.
    assert_eq!(same("$a, $b", "<r/>", "(1, 2), 3", "(1, 2), 3"), "true");
    assert_eq!(same("$a, $b", "<r/>", "(1, 2), 3", "1, (2, 3)"), "false");
    assert_eq!(same("$a, $b", "<r/>", "(), 1", "1, ()"), "false");
    assert_eq!(same("$a, $b", "<r/>", "(), ()", "(), ()"), "true");
    // A node argument is the same call only for the same node.
    assert_eq!(
        run(&format!(
            "{MEMO}($n) {{ <r/> }}; let $x := <x/>, $y := <x/> \
             return (local:m($x) is local:m($x), local:m($x) is local:m($y))"
        ))
        .unwrap(),
        "true false"
    );
    // Results of no item, one item and several items come back as they
    // were, on the first call and on a later one.
    for (body, expected) in [("()", "0 0"), ("$a + 1", "1 1"), ("($a, $a, $a)", "3 3")] {
        assert_eq!(
            run(&format!(
                "{MEMO}($a) {{ {body} }}; (count(local:m(1)), count(local:m(1)))"
            ))
            .unwrap(),
            expected,
            "{body}"
        );
    }
    assert_eq!(
        run(&format!(
            "{MEMO}($a) {{ ($a, $a + 1) }}; (local:m(1), local:m(1), local:m(5))"
        ))
        .unwrap(),
        "1 2 1 2 5 6"
    );
    // A function argument cannot be compared, so nothing is kept.
    assert_eq!(same("$a", "<r/>", "abs#1", "abs#1"), "false");
}

#[test]
fn a_type_test_reads_a_variable_and_the_context_item_where_they_are() {
    for (value, ty, expected) in [
        ("1", "xs:integer", "true"),
        ("1", "xs:string", "false"),
        ("1", "xs:integer+", "true"),
        ("(1, 2)", "xs:integer", "false"),
        ("(1, 2)", "xs:integer+", "true"),
        ("(1, 'a')", "xs:integer+", "false"),
        ("()", "xs:integer?", "true"),
        ("()", "xs:integer", "false"),
        ("()", "empty-sequence()", "true"),
        ("<a/>", "node()", "true"),
        ("<a/>", "element(b)", "false"),
        ("map { 1: 2 }", "map(*)", "true"),
    ] {
        for q in [
            format!("let $x := {value} return $x instance of {ty}"),
            format!("let $x := {value} return ($x, ())[position() < 9] instance of {ty}"),
            format!("let $x := {value} return if ($x instance of {ty}) then true() else false()"),
            format!("let $x := {value} return not($x instance of {ty}) = false()"),
        ] {
            assert_eq!(run(&q).unwrap(), expected, "{q}");
        }
    }
    assert_eq!(
        run("(1, 'a', <b/>) ! (. instance of xs:integer)").unwrap(),
        "true false false"
    );
    assert_eq!(
        run("(1, 'a', <b/>)[. instance of node()] ! name()").unwrap(),
        "b"
    );
    assert_eq!(run("(1, 'a')[not(. instance of xs:integer)]").unwrap(), "a");
    // No context item is an error, in a condition too.
    assert_eq!(run(". instance of xs:integer").unwrap_err(), "XPDY0002");
    assert_eq!(
        run("if (. instance of xs:integer) then 1 else 2").unwrap_err(),
        "XPDY0002"
    );
}

#[test]
fn a_conditional_as_a_condition_has_the_value_of_its_branch() {
    for (q, expected) in [
        (
            "if (if ($x = 1) then true() else false()) then 'y' else 'n'",
            "y",
        ),
        (
            "if (if ($x = 2) then true() else false()) then 'y' else 'n'",
            "n",
        ),
        ("if (if ($x = 1) then $x else ()) then 'y' else 'n'", "y"),
        ("if (if ($x = 2) then $x else ()) then 'y' else 'n'", "n"),
        ("if (if ($x = 1) then <a/> else 0) then 'y' else 'n'", "y"),
        ("if (if ($x = 1) then '' else 'a') then 'y' else 'n'", "n"),
        ("(1, 2, 3)[if (. = $x) then false() else true()]", "2 3"),
        (
            "if (not(if ($x = 1) then () else 1)) then 'y' else 'n'",
            "y",
        ),
        (
            "if ((if ($x = 1) then 0 else 1) or (if ($x = 1) then 1 else 0)) then 'y' else 'n'",
            "y",
        ),
    ] {
        let direct = run(&format!("let $x := 1 return {q}"));
        assert_eq!(direct.as_deref(), Ok(expected), "{q}");
    }
    // Only the branch taken is computed.
    assert_eq!(
        run("if (if (1 = 1) then true() else error()) then 'y' else 'n'").unwrap(),
        "y"
    );
    // A value with no truth value is an error, as it is without the
    // conditional in between; an error of the inner condition is its own.
    assert_eq!(
        run("if (if (1 = 1) then (1, 2) else ()) then 'y' else 'n'").unwrap_err(),
        "FORG0006"
    );
    assert_eq!(
        run("if (if (1 idiv 0) then 1 else 2) then 'y' else 'n'").unwrap_err(),
        "FOAR0001"
    );
    assert_eq!(
        run("if (if (xs:date('2020-01-01')) then 1 else 2) then 'y' else 'n'").unwrap_err(),
        "FORG0006"
    );
}

#[test]
fn exists_and_empty_of_a_variable_as_a_condition() {
    for (value, exists) in [
        ("()", false),
        ("1", true),
        ("(1, 2)", true),
        ("<a/>", true),
        ("0", true),
        ("''", true),
    ] {
        for (q, expected) in [
            ("if (exists($x)) then 'y' else 'n'", exists),
            ("if (empty($x)) then 'n' else 'y'", exists),
            ("if (not(empty($x))) then 'y' else 'n'", exists),
            (
                "if (exists(($x, ())[position() < 9])) then 'y' else 'n'",
                exists,
            ),
            ("if (exists($x) and true()) then 'y' else 'n'", exists),
            ("if (exists($x)) then 'y' else 'n'", exists),
            ("('y'[exists($x)], 'n'[empty($x)])", exists),
        ] {
            assert_eq!(
                run(&format!("let $x := {value} return {q}")).unwrap(),
                if expected { "y" } else { "n" },
                "{q} with {value}"
            );
        }
    }
    // XPath 1.0 compatibility mode gives the same answers.
    let compat = DynamicContext {
        xpath1_compatibility: true,
        ..DynamicContext::default()
    };
    assert_eq!(
        run_with(
            "for $x in (1, 2) return if (exists($x)) then 'y' else 'n'",
            &compat
        )
        .unwrap(),
        "y y"
    );
    assert_eq!(
        run_with(
            "let $x := () return if (empty($x)) then 'y' else 'n'",
            &compat
        )
        .unwrap(),
        "y"
    );
}

#[test]
fn a_call_that_gives_one_item_is_used_as_one_value() {
    // A call as an operand, a condition and a `return`, of a function
    // whose result type or body says it gives at most one item, and of
    // one that does not say so. The answers are the same.
    for (signature, body) in [
        ("($x)", "$x + 1"),
        ("($x) as xs:integer", "$x + 1"),
        ("($x) as xs:integer?", "$x + 1"),
        ("($x) as xs:integer*", "$x + 1"),
        ("($x) as item()", "($x + 1, ())[1]"),
        ("($x)", "($x + 1, ())[1]"),
        ("($x as xs:integer) as xs:integer", "$x + 1"),
    ] {
        let f = format!("declare function local:f{signature} {{ {body} }}; ");
        for (q, expected) in [
            ("local:f(1) + local:f(2)", "5"),
            ("-local:f(1)", "-2"),
            ("local:f(local:f(1))", "3"),
            ("for $i in 1 to 3 return local:f($i)", "2 3 4"),
            ("for $i in 1 to 3 return local:f($i) * 2", "4 6 8"),
            ("if (local:f(-1)) then 'y' else 'n'", "n"),
            ("if (local:f(1)) then 'y' else 'n'", "y"),
            ("(1 to 3)[local:f(.) = 3]", "2"),
            ("local:f(1) eq 2", "true"),
            ("local:f(1) || 'x'", "2x"),
            ("string-join((1 to 3) ! local:f(.), ',')", "2,3,4"),
            ("let $v := local:f(1) return ($v, $v)", "2 2"),
            ("abs(local:f(-5))", "4"),
        ] {
            assert_eq!(
                run(&format!("{f}{q}")).as_deref(),
                Ok(expected),
                "{signature} {body}: {q}"
            );
        }
    }
    // The empty sequence from such a function.
    for signature in ["($x)", "($x) as xs:integer?", "($x) as empty-sequence()"] {
        let body = if signature.ends_with("()") {
            "()"
        } else {
            "$x + ()"
        };
        let f = format!("declare function local:f{signature} {{ {body} }}; ");
        assert_eq!(
            run(&format!("{f}count(local:f(1))")).unwrap(),
            "0",
            "{signature}"
        );
        assert_eq!(
            run(&format!("{f}local:f(1) + 1")).unwrap(),
            "",
            "{signature}"
        );
        assert_eq!(
            run(&format!("{f}for $i in 1 to 3 return local:f($i)")).unwrap(),
            "",
            "{signature}"
        );
        assert_eq!(
            run(&format!("{f}if (local:f(1)) then 'y' else 'n'")).unwrap(),
            "n",
            "{signature}"
        );
    }
    // A result that breaks the declared type is an error wherever the
    // call stands.
    let f = "declare function local:f($x) as xs:integer { ($x, $x) }; ";
    for q in [
        "local:f(1)",
        "local:f(1) + 1",
        "for $i in 1 to 3 return local:f($i)",
        "if (local:f(1)) then 'y' else 'n'",
    ] {
        assert_eq!(run(&format!("{f}{q}")).unwrap_err(), "XPTY0004", "{q}");
    }
    // A `return` is still computed only when its item is asked for.
    assert_eq!(
        run("declare function local:f($x) as xs:integer { 4 idiv $x }; \
             (for $i in (1, 0) return local:f($i))[1]")
        .unwrap(),
        "4"
    );
    assert_eq!(
        run("declare function local:f($x) { 4 idiv $x }; \
             (for $i in (1, 0) return local:f($i))[1]")
        .unwrap(),
        "4"
    );
    // A function that may give several items is not cut short.
    assert_eq!(
        run("declare function local:f($x) { $x }; \
             for $i in 1 to 2 return local:f(($i, $i))")
        .unwrap(),
        "1 1 2 2"
    );
    assert_eq!(
        run("declare function local:f($x) as xs:integer+ { $x }; count(local:f((1, 2, 3)))")
            .unwrap(),
        "3"
    );
    // An external function without an implementation says so.
    assert_eq!(
        run("declare function local:f($x) as xs:integer external; local:f(1) + 1").unwrap_err(),
        "NIMP0001"
    );
    assert_eq!(
        run("declare function local:f($x) external; local:f(1)").unwrap_err(),
        "NIMP0001"
    );
}
