//! A call of a built-in function that the function library answers is
//! handed to it without a list for each argument, for all of them and for
//! the result; the library finds a function it has found before without
//! comparing its name with every name in front of it; and a call whose
//! type allows one item at most is a value where an operand, a `return`
//! or a `let` asks for one (performance review of 25 Nov 2026, finding
//! Q4, stage 5, part 2). The answers and the errors must be those of the
//! general way, which a function item, an older language version and
//! XPath 1.0 compatibility mode still take.

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, Interrupt, StopReason, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn run_as(q: &str, version: Version, dc: &DynamicContext) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, version);
    let module = analyze_query(q, &ctx, &NoModules).map_err(|e| e.code().to_string())?;
    let plan = lower(&module).map_err(|e| format!("{e:?}"))?;
    let seq = evaluate_to_sequence(&plan, dc).map_err(|e| e.code.to_string())?;
    Ok(serialize(&seq, &Params::for_method(Method::Text)).unwrap())
}

fn run(q: &str) -> Result<String, String> {
    run_as(q, Version::V3_1, &DynamicContext::default())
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

/// What the error of a query says.
fn message(q: &str) -> String {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).unwrap_or_else(|e| panic!("{q}: {e:?}"));
    let plan = lower(&module).unwrap_or_else(|e| panic!("{q}: {e:?}"));
    match evaluate_to_sequence(&plan, &DynamicContext::default()) {
        Ok(_) => panic!("{q}: no error"),
        Err(e) => e.message,
    }
}

/// The answer of a call written directly, which must also be the answer
/// of the same call through a function item (`name#arity`), which is
/// given its arguments as lists. `name` is the function, `args` its
/// arguments.
fn both(name: &str, args: &[&str]) -> Result<String, String> {
    let direct = run(&format!("{name}({})", args.join(", ")));
    let item = run(&format!(
        "let $f := {name}#{} return $f({})",
        args.len(),
        args.join(", ")
    ));
    assert_eq!(direct, item, "{name}({})", args.join(", "));
    direct
}

fn same(name: &str, args: &[&str]) -> String {
    both(name, args).unwrap_or_else(|e| panic!("{name}({}): {e}", args.join(", ")))
}

#[test]
fn every_number_of_arguments_reaches_the_function_in_order() {
    // None, one, two, three and four arguments are held without a list.
    assert_eq!(same("true", &[]), "true");
    assert_eq!(same("math:pi", &[]).get(..6), Some("3.1415"));
    assert_eq!(
        ok("current-date() instance of xs:date, current-dateTime() eq current-dateTime()"),
        "true true"
    );
    assert_eq!(same("upper-case", &["'abc'"]), "ABC");
    assert_eq!(same("substring", &["'abcdef'", "2"]), "bcdef");
    assert_eq!(same("substring", &["'abcdef'", "2", "3"]), "bcd");
    assert_eq!(same("translate", &["'abcabc'", "'ab'", "'x'"]), "xcxc");
    assert_eq!(
        same("replace", &["'abcABC'", "'b'", "'-'", "'i'"]),
        "a-cA-C"
    );
    assert_eq!(same("tokenize", &["'a1b22c'", "'[0-9]+'"]), "a b c");
    // Five, six and seven are held in a list.
    assert_eq!(
        same(
            "format-date",
            &[
                "xs:date('2026-11-26')",
                "'[D1]/[M1]/[Y1]'",
                "'en'",
                "()",
                "()"
            ]
        ),
        "26/11/2026"
    );
    assert_eq!(same("concat", &["1", "'b'", "3", "'d'", "5"]), "1b3d5");
    assert_eq!(
        same("concat", &["1", "'b'", "3", "'d'", "5", "'f'"]),
        "1b3d5f"
    );
    assert_eq!(
        same("concat", &["1", "'b'", "3", "'d'", "5", "'f'", "7"]),
        "1b3d5f7"
    );
    // Eight and more go the general way.
    assert_eq!(
        same("concat", &["1", "'b'", "3", "'d'", "5", "'f'", "7", "'h'"]),
        "1b3d5f7h"
    );
    assert_eq!(
        same(
            "concat",
            &["1", "'b'", "3", "'d'", "5", "'f'", "7", "'h'", "9", "'j'"]
        ),
        "1b3d5f7h9j"
    );
    // Each argument is the one written in its place.
    assert_eq!(same("substring", &["'abcdef'", "3", "2"]), "cd");
    assert_eq!(same("substring", &["'abcdef'", "2", "3"]), "bcd");
    assert_eq!(same("string-join", &["('a', 'b', 'c')", "'-'"]), "a-b-c");
    assert_eq!(same("index-of", &["(5, 6, 5)", "5"]), "1 3");
}

#[test]
fn arguments_are_evaluated_from_left_to_right() {
    let first = "error((), 'first')";
    let second = "error((), 'second')";
    let code = |q: &str| message(q);
    let expected = "first";
    assert_eq!(code(second), "second");
    for q in [
        format!("concat({first}, {second})"),
        format!("substring({first}, {second})"),
        format!("substring({first}, 1, {second})"),
        format!("replace('a', {first}, {second}, 'i')"),
        format!("replace({first}, 'a', {second}, 'i')"),
        format!("concat('a', 'b', 'c', 'd', {first}, {second})"),
        format!("concat('a', 'b', 'c', 'd', 'e', 'f', 'g', {first}, {second})"),
    ] {
        assert_eq!(code(&q), expected, "{q}");
    }
    // An argument that fails is the error, not what the function would
    // say about the arguments in front of it.
    assert_eq!(code(&format!("substring(1, {first})")), expected);
    // The arguments in front are all right: the function's own error.
    assert_eq!(err("substring(1, 2)"), "XPTY0004");
}

#[test]
fn arguments_are_converted_by_the_rules_of_their_places() {
    // Untyped values and nodes are cast to what the parameter expects, in
    // every place.
    assert_eq!(
        same("substring", &["<a>abcdef</a>", "<b>2</b>", "<c>3</c>"]),
        "bcd"
    );
    assert_eq!(
        same("abs", &["xs:untypedAtomic('-3')"]) + &ok("abs(<a>-3</a>) instance of xs:double"),
        "3true"
    );
    assert_eq!(
        same(
            "format-date",
            &[
                "<d>2026-11-26</d>",
                "<p>[Y1]</p>",
                "<l>en</l>",
                "()",
                "<p>Europe/Prague</p>"
            ]
        ),
        "2026"
    );
    assert_eq!(
        same("replace", &["<a>abc</a>", "<b>b</b>", "<c>-</c>"]),
        "a-c"
    );
    // A value of the wrong type is refused in whatever place it stands.
    assert_eq!(both("upper-case", &["1"]).unwrap_err(), "XPTY0004");
    assert_eq!(
        both("substring", &["'abc'", "'b'"]).unwrap_err(),
        "XPTY0004"
    );
    assert_eq!(
        both("replace", &["'abc'", "'b'", "3"]).unwrap_err(),
        "XPTY0004"
    );
    assert_eq!(
        both("replace", &["'abc'", "'b'", "'-'", "4"]).unwrap_err(),
        "XPTY0004"
    );
    assert_eq!(both("abs", &["<a>three</a>"]).unwrap_err(), "FORG0001");
}

#[test]
fn a_function_is_found_again_whatever_was_called_before() {
    // The same name in three namespaces, in every order, more than once.
    let calls = [
        ("contains('abc', 'b')", "true"),
        ("map:contains(map { 'a': 1 }, 'b')", "false"),
        ("string(head((7, 8)))", "7"),
        ("string(array:head([9, 8]))", "9"),
        ("string-join(reverse((1, 2)) ! string(.))", "21"),
        ("string(array:size(array:reverse([1, 2, 3])))", "3"),
        ("string-join(remove((1, 2, 3), 2) ! string(.))", "13"),
        ("string(map:size(map:remove(map { 1: 1, 2: 2 }, 2)))", "1"),
        ("string(array:size(array:remove([1, 2, 3], 2)))", "2"),
        (
            "string-join(for-each((1, 2), function($i) { string($i + 1) }))",
            "23",
        ),
        ("string(array:size(array:for-each([1, 2], abs#1)))", "2"),
        (
            "string-join(map:for-each(map { 1: 2 }, function($k, $v) { string($k + $v) }))",
            "3",
        ),
        (
            "string-join(filter((1, 2, 3), function($i) { $i > 1 }) ! string(.))",
            "23",
        ),
        (
            "string(array:size(array:filter([1, 2, 3], function($i) { $i > 1 })))",
            "2",
        ),
        ("string-join(sort((3, 1, 2)) ! string(.))", "123"),
        ("string(array:sort([3, 1, 2])(1))", "1"),
    ];
    for turn in 0..3 {
        for step in 0..calls.len() {
            // A different order each turn.
            let (call, expected) = calls[(step * (2 * turn + 1) + turn) % calls.len()];
            assert_eq!(ok(call), expected, "{call}");
        }
    }
    let all = calls
        .iter()
        .map(|(call, _)| *call)
        .collect::<Vec<_>>()
        .join(", ");
    let expected = calls
        .iter()
        .map(|(_, expected)| *expected)
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(
        ok(&format!(
            "for $turn in 1 to 3 return string-join(({all}), ' ')"
        )),
        [expected.as_str(); 3].join(" ")
    );
}

#[test]
fn a_function_is_found_again_for_each_number_of_arguments() {
    // One name with several numbers of arguments, in turns, and functions
    // from every part of the library between them.
    let q = "for $i in 1 to 3 return string-join((
        string-join(('a', 'b')),
        string-join(('a', 'b'), '-'),
        substring('abcdef', $i),
        substring('abcdef', $i, 2),
        string(round(2.567)),
        string(round(2.567, $i)),
        tokenize(' a  b ')[2],
        tokenize('a,b', ',')[2],
        string(abs(-$i)),
        upper-case('x'),
        string(year-from-date(xs:date('2026-11-26'))),
        string(node-name(<n/>)),
        local-name(<m/>),
        format-integer($i, 'w'),
        format-number($i, '00'),
        format-date(xs:date('2026-11-26'), '[Y]'),
        encode-for-uri('a b'),
        serialize(<s/>),
        string(parse-xml('<p>x</p>')),
        xml-to-json(json-to-xml('[1]')),
        string(parse-json('{\"a\": 5}')?a),
        string(parse-ietf-date('Thu, 26 Nov 2026 10:00:00 GMT') instance of xs:dateTime),
        string(deep-equal((1, 2), (1, 2))),
        string(math:pow(2, $i)),
        string(true()),
        string(not(false()))
    ), ' ')";
    let turn = |i: u32, from: &str, two: &str, rounded: &str, word: &str| {
        format!(
            "ab a-b {from} {two} 3 {rounded} b b {i} X 2026 n m {word} 0{i} 2026 a%20b <s/> x \
             [1] 5 true true {} true true",
            2u32.pow(i)
        )
    };
    assert_eq!(
        ok(q),
        [
            turn(1, "abcdef", "ab", "2.6", "one"),
            turn(2, "bcdef", "bc", "2.57", "two"),
            turn(3, "cdef", "cd", "2.567", "three"),
        ]
        .join(" ")
    );
}

#[test]
fn a_call_of_one_item_is_a_value_where_one_is_asked_for() {
    // An operand, a `return` and a `let`, and the same call inside a
    // sequence, which is the general way.
    for (direct, general, expected) in [
        ("abs(-3) + 1", "(abs(-3), ())[position() < 9] + 1", "4"),
        (
            "string-length('abc') * 2",
            "(string-length('abc'), ())[position() < 9] * 2",
            "6",
        ),
        ("-abs(3)", "-(abs(3), ())[position() < 9]", "-3"),
        ("abs(()) + 1", "(abs(()), ())[position() < 9] + 1", ""),
        (
            "for $i in 1 to 3 return abs($i - 3)",
            "for $i in 1 to 3 return (abs($i - 3), ())[position() < 9]",
            "2 1 0",
        ),
        (
            "for $i in (1, (), 3) return abs(())",
            "for $i in (1, (), 3) return (abs(()), ())",
            "",
        ),
        (
            "let $x := upper-case('a') return ($x, $x)",
            "let $x := (upper-case('a'), ())[position() < 9] return ($x, $x)",
            "A A",
        ),
        (
            "upper-case('a') || lower-case('B')",
            "(upper-case('a'), ())[1] || (lower-case('B'), ())[1]",
            "Ab",
        ),
        ("abs(-3) = 3", "(abs(-3), ())[position() < 9] = 3", "true"),
        ("abs(-3) eq 3", "(abs(-3), ())[position() < 9] eq 3", "true"),
        (
            "math:sqrt(16) + string-length(substring('abcdef', 2, 3))",
            "(math:sqrt(16), ())[1] + (string-length(substring('abcdef', 2, 3)), ())[1]",
            "7",
        ),
        (
            "let $a := <a n='4'/> return number($a/@n) + 1",
            "let $a := <a n='4'/> return (number($a/@n), ())[1] + 1",
            "5",
        ),
        (
            "string(node-name(<a/>)) || string(node-name(()))",
            "(string(node-name(<a/>)), ())[1] || (string(node-name(())), ())[1]",
            "a",
        ),
    ] {
        assert_eq!(ok(direct), expected, "{direct}");
        assert_eq!(ok(general), expected, "{general}");
    }
    // The errors are the same too.
    assert_eq!(err("abs('a') + 1"), "XPTY0004");
    assert_eq!(err("(abs('a'), ())[position() < 9] + 1"), "XPTY0004");
    assert_eq!(err("upper-case(1) || 'a'"), "XPTY0004");
    assert_eq!(err("xs:integer(substring('a1', 1, 1)) + 1"), "FORG0001");
    assert_eq!(
        err("for $i in 1 to 3 return abs(xs:untypedAtomic('x'))"),
        "FORG0001"
    );
}

#[test]
fn a_call_that_may_give_more_stays_a_sequence() {
    assert_eq!(
        ok("for $i in 1 to 2 return reverse((1, 2, $i))"),
        "1 2 1 2 2 1"
    );
    assert_eq!(ok("for $i in 1 to 2 return tokenize('a b')"), "a b a b");
    assert_eq!(err("tokenize('a b') || 'c'"), "XPTY0004");
    assert_eq!(err("reverse((1, 2)) + 1"), "XPTY0004");
    assert_eq!(ok("reverse(1) + 1"), "2");
    assert_eq!(
        ok("let $x := distinct-values((1, 1, 2)) return count($x)"),
        "2"
    );
    assert_eq!(ok("string-to-codepoints('ab') ! (. + 1)"), "98 99");
    // The functions that read their argument as a stream still do.
    assert_eq!(ok("count((1, 2)) + 1"), "3");
    assert_eq!(ok("head((5, 6)) + 1"), "6");
    assert_eq!(ok("head(()) + 1"), "");
    assert_eq!(ok("exists(()) = false()"), "true");
    assert_eq!(ok("for $i in 1 to 2 return not($i = 1)"), "false true");
    assert_eq!(
        ok("for $i in 1 to 2 return subsequence((4, 5, 6), $i, 2)"),
        "4 5 5 6"
    );
    assert_eq!(ok("codepoints-to-string((97, 98)) || 'c'"), "abc");
}

#[test]
fn the_functions_the_evaluator_answers_keep_their_ways() {
    // The static base URI, for a call and for a function item.
    let based = "declare base-uri 'http://example.org/a/'; ";
    assert_eq!(
        ok(&format!("{based}resolve-uri('b')")),
        "http://example.org/a/b"
    );
    assert_eq!(
        ok(&format!("{based}let $f := resolve-uri#1 return $f('b')")),
        "http://example.org/a/b"
    );
    assert_eq!(
        ok("resolve-uri('b', 'http://example.org/c/')"),
        "http://example.org/c/b"
    );
    // A decimal format the query declares.
    assert_eq!(
        ok(
            "declare decimal-format local:de decimal-separator = ',' grouping-separator = '.'; \
            format-number(1234.5, '#.##0,00', 'local:de')"
        ),
        "1.234,50"
    );
    assert_eq!(ok("format-number(1234.5, '#,##0.00')"), "1,234.50");
    // The fallback function of `parse-json` and `json-to-xml`.
    assert_eq!(
        ok(r#"parse-json('"a\u0000b"', map { 'fallback': function($s) { '?' } })"#),
        "a?b"
    );
    assert_eq!(
        ok(r#"string(json-to-xml('"a\u0000b"', map { 'fallback': function($s) { '?' } }))"#),
        "a?b"
    );
    assert_eq!(
        ok(r#"parse-json('"ab"', map { 'liberal': false() })"#),
        "ab"
    );
    // `error`, with and without arguments.
    assert_eq!(err("error()"), "FOER0000");
    assert_eq!(message("error((), 'told')"), "told");
    assert_eq!(err("error('told')"), "XPTY0004");
    // The result of `analyze-string` is in the `fn` namespace.
    assert_eq!(
        ok("string-join(analyze-string('a1b', '[0-9]')/* ! local-name(.), ' ')"),
        "non-match match non-match"
    );
    // Functions that call a function they are given.
    assert_eq!(ok("for-each((-1, -2), abs#1)"), "1 2");
    assert_eq!(
        ok("fold-left((1, 2, 3), 0, function($a, $b) { $a + $b })"),
        "6"
    );
    assert_eq!(ok("apply(concat#3, ['a', 'b', 'c'])"), "abc");
    assert_eq!(ok("function-lookup(xs:QName('fn:abs'), 1)(-2)"), "2");
    assert_eq!(ok("function-arity(substring#3) + 1"), "4");
    assert_eq!(ok("local-name-from-QName(function-name(abs#1))"), "abs");
    assert_eq!(
        ok("array:fold-left([1, 2, 3], 0, function($a, $b) { $a + $b })"),
        "6"
    );
    // Documents and resources.
    assert_eq!(ok("doc-available('urn:nowhere') or false()"), "false");
    assert_eq!(
        ok("unparsed-text-available('urn:nowhere') or false()"),
        "false"
    );
    assert_eq!(err("count(collection())"), "FODC0002");
    // A random number generator.
    assert_eq!(
        ok("random-number-generator(7)?number = random-number-generator(7)?number"),
        "true"
    );
    // Partial application of a function the library answers.
    assert_eq!(ok("substring('abcdef', ?, 2)(3)"), "cd");
}

/// The functions of Urdr's own namespace that the evaluator answers,
/// which XSLT's generated code calls: none of them is in the library.
#[test]
fn urdr_s_own_functions_keep_their_ways() {
    // `urdr:guard` gives what its function gives, and finds a call with
    // the same key inside itself.
    assert_eq!(ok("urdr:guard('k', 'XTDE0640', function() { 1 }) + 1"), "2");
    assert_eq!(
        ok("urdr:guard('k', 'XTDE0640', function() {
              urdr:guard('other', 'XTDE0640', function() { 2 })
            })"),
        "2"
    );
    assert!(
        message(
            "urdr:guard('k', 'XTDE0640', function() {
               urdr:guard('k', 'XTDE0640', function() { 1 })
             })"
        )
        .contains("circularity")
    );
    // The accumulators that apply to a tree.
    assert_eq!(
        ok("let $d := document { <a><b/></a> }
            return urdr:use-accumulators($d, 'Q{}one') ! (
              urdr:accumulator-applicable(., 'Q{}one'),
              urdr:accumulator-applicable(a/b, 'Q{}one'),
              urdr:accumulator-applicable(., 'Q{}two'),
              urdr:accumulator-applicable(<other/>, 'Q{}two')
            )"),
        "true true false true"
    );
    // A copy that keeps the accumulator values of its original.
    assert_eq!(
        ok("let $o := <o><c/></o>
            let $copy := urdr:copy-accumulators(<o><c/></o>, $o)
            return (
              urdr:accumulator-original($copy) is $o,
              urdr:accumulator-original($copy/c) is $o/c,
              urdr:accumulator-original($o) is $o,
              urdr:accumulator-original($copy) is $copy
            )"),
        "true true true false"
    );
    // A result document is noted, and listed.
    assert_eq!(
        ok("let $r := urdr:result-document('urn:out', <r/>)
            return (name($r), count(urdr:result-documents()))"),
        "r 1"
    );
    // One of the library's.
    assert_eq!(
        ok("count(urdr:in-scope-namespaces(<p:a xmlns:p='urn:p'/>)) ge 1"),
        "true"
    );
}

#[test]
fn an_older_version_and_compatibility_mode_go_the_general_way() {
    let dc = DynamicContext::default();
    let old = |q: &str| run_as(q, Version::V3_0, &dc);
    assert_eq!(old("abs(-3) + 1").unwrap(), "4");
    assert_eq!(
        old("substring('abcdef', 2, 3) || upper-case('x')").unwrap(),
        "bcdX"
    );
    assert_eq!(old("upper-case(1)").unwrap_err(), "XPTY0004");

    let compatible = DynamicContext {
        xpath1_compatibility: true,
        ..DynamicContext::default()
    };
    let first =
        |q: &str| run_as(q, Version::V3_1, &compatible).unwrap_or_else(|e| panic!("{q}: {e}"));
    // A number where a string is expected, and the first of a sequence.
    assert_eq!(first("string-length(123) + 1"), "4");
    assert_eq!(first("substring(('abc', 'd'), 2)"), "bc");
    assert_eq!(first("upper-case(('a', 'b')) || 'c'"), "Ac");
    assert_eq!(err("upper-case(('a', 'b')) || 'c'"), "XPTY0004");
}

#[test]
fn a_call_is_stopped_and_counted_as_before() {
    // A query that has been stopped does not get through a call.
    let cancelled = DynamicContext::default();
    cancelled.interrupt.stop(StopReason::Cancelled);
    for q in [
        "abs(-3) + 1",
        "upper-case('a')",
        "concat('a', 'b', 'c', 'd', 'e')",
    ] {
        assert_eq!(
            run_as(q, Version::V3_1, &cancelled).unwrap_err(),
            "CANC0001",
            "{q}"
        );
    }
    // What a call gives counts against the memory limit.
    let limited = |bytes: usize| DynamicContext {
        interrupt: Interrupt::with_memory_limit(None, None, Some(bytes)),
        ..DynamicContext::default()
    };
    let big = "x".repeat(50_000);
    for q in [
        format!("string-length(upper-case('{big}')) + 1"),
        format!("string-length(concat('{big}', 'a', 'b', 'c', 'd')) - 3"),
    ] {
        assert_eq!(
            run_as(&q, Version::V3_1, &limited(4 << 20)).unwrap(),
            "50001"
        );
        assert_eq!(
            run_as(&q, Version::V3_1, &limited(10_000)).unwrap_err(),
            "LIMT0001"
        );
    }
}
