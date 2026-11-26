//! A single value is passed on as it is, with no stream and no list for
//! it, through more of the evaluator (performance review of 25 Nov 2026,
//! finding Q4, stage 5, part 4): a conditional, the body of `try` and the
//! code of a module hand on the value of their part; a comparison, `and`
//! and `or`, a quantified expression, `instance of`, `||`, a map
//! constructor, `position()`, `last()`, a global variable of one item,
//! `not`, `boolean`, and `exists`, `empty` and `count` of a variable give
//! their one item directly; a condition reads what a function returned
//! where it is; and a general comparison makes no list for an atomic
//! value. The values, the errors and what counts against the memory limit
//! must be what they were.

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

/// Global variables of no item, one and three, and a function that
/// binds local ones of the same and a node with two children: `{E}` is
/// evaluated in its body, and `{P}` is where the function's value goes.
const FRAME: &str = "declare variable $g0 := (); \
     declare variable $g1 := 5; \
     declare variable $g3 := (1, 2, 3); \
     declare function local:in() { \
       let $e := (), $o := 5, $m := (1, 2, 3), $s := 'abc', \
           $n := <a><b>1</b><b>2</b></a> \
       return {E} \
     }; ";

/// Where a whole value is wanted; `{V}` is the value. Each gives the
/// value's items and then their number.
const PLACES: [&str; 12] = [
    // As it is, and as the value of a function body with a type.
    "local:in(), count(local:in())",
    "declare function local:f() as item()* { local:in() }; (local:f(), count(local:f()))",
    // An argument, without and with a declared type.
    "declare function local:g($v) { $v, count($v) }; local:g(local:in())",
    "declare function local:g($v as item()*) { $v, count($v) }; local:g(local:in())",
    // A `let`, without and with a declared type.
    "let $x := local:in() return ($x, count($x))",
    "let $x as item()* := local:in() return ($x, count($x))",
    // The body of `try`, and a clause that catches.
    "let $t := try { local:in() } catch * { 'caught' } return ($t, count($t))",
    "let $t := try { error() } catch * { local:in() } return ($t, count($t))",
    // The value of a map entry.
    "let $m := map { 'k': local:in() } return ($m?k, count($m?k))",
    // Both branches of a conditional, and a conditional in a `try` in a
    // conditional.
    "let $x := if (count(local:in()) ge 0) then local:in() else 'no' return ($x, count($x))",
    "let $x := if (count(local:in()) lt 0) then 'no' else local:in() return ($x, count($x))",
    "let $x := if (true()) then try { if (1 = 1) then local:in() else () } catch * { 'no' } \
     else 'no' return ($x, count($x))",
];

/// The value `expr` gives inside [`FRAME`], in every one of [`PLACES`]:
/// the same everywhere.
fn everywhere(expr: &str) -> Result<String, String> {
    let frame = FRAME.replace("{E}", expr);
    let mut answers = PLACES.iter().map(|place| {
        let q = format!("{frame}{place}");
        (run(&q), q)
    });
    let (first, q) = answers.next().expect("PLACES is not empty");
    for (answer, other) in answers {
        // A `try` catches what the others raise.
        if other.contains("try { local:in() }") && first.is_err() {
            assert_eq!(answer, Ok("caught 1".to_owned()), "{other}");
        } else if other.contains("catch * { 'no' }") && first.is_err() {
            assert_eq!(answer, Ok("no 1".to_owned()), "{other}");
        } else {
            assert_eq!(answer, first, "{other}\n{q}");
        }
    }
    first
}

fn value(expr: &str) -> String {
    everywhere(expr).unwrap_or_else(|e| panic!("{expr}: {e}"))
}

fn error(expr: &str) -> String {
    match everywhere(expr) {
        Ok(v) => panic!("{expr}: no error, but {v}"),
        Err(e) => e,
    }
}

#[test]
fn one_boolean_is_given_without_a_stream() {
    for (expr, expected) in [
        // General comparisons: one value on each side, many, none, nodes.
        ("$o = 5", "true 1"),
        ("$o = 6", "false 1"),
        ("$m = 2", "true 1"),
        ("$m = 7", "false 1"),
        ("$e = 1", "false 1"),
        ("1 = $e", "false 1"),
        ("$n/b = 2", "true 1"),
        ("$n/b != 1", "true 1"),
        ("$g3 > $g1", "false 1"),
        ("$g3 < $g1", "true 1"),
        // Value comparisons: an operand of no item gives no item.
        ("$o eq 5", "true 1"),
        ("$o lt 5", "false 1"),
        ("$e eq 5", "0"),
        ("$o eq $e", "0"),
        ("$g0 eq $g1", "0"),
        // Node comparisons.
        ("$n/b[1] is $n/b[1]", "true 1"),
        ("$n/b[1] is $n/b[2]", "false 1"),
        ("$n/b[1] << $n/b[2]", "true 1"),
        ("$e is $n", "0"),
        ("$n is $e", "0"),
        // `and`, `or`.
        ("$o = 5 and $m = 2", "true 1"),
        ("$o = 5 and $m = 7", "false 1"),
        ("$o = 1 or $m = 9", "false 1"),
        ("$o = 1 or $n", "true 1"),
        ("$e and error()", "false 1"),
        ("$o or error()", "true 1"),
        // Quantified expressions.
        ("some $x in $m satisfies $x = 2", "true 1"),
        ("some $x in $e satisfies $x = 2", "false 1"),
        ("every $x in $m satisfies $x = 2", "false 1"),
        ("every $x in $e satisfies $x = 2", "true 1"),
        ("some $x in $m, $y in $g3 satisfies $x + $y = 6", "true 1"),
        // `instance of`.
        ("$o instance of xs:integer", "true 1"),
        ("$m instance of xs:integer", "false 1"),
        ("$m instance of xs:integer+", "true 1"),
        ("$e instance of empty-sequence()", "true 1"),
        ("$g1 instance of xs:string", "false 1"),
        // `not` and `boolean` of anything, `exists` and `empty` of a
        // variable.
        ("not($e)", "true 1"),
        ("not($o)", "false 1"),
        ("not($n)", "false 1"),
        ("not($n/c)", "true 1"),
        ("not($o = 5)", "false 1"),
        ("not(not($s))", "true 1"),
        ("boolean($n)", "true 1"),
        ("boolean($n/b)", "true 1"),
        ("boolean($e)", "false 1"),
        ("boolean($s)", "true 1"),
        ("boolean($g0)", "false 1"),
        ("exists($e)", "false 1"),
        ("exists($o)", "true 1"),
        ("exists($m)", "true 1"),
        ("empty($e)", "true 1"),
        ("empty($o)", "false 1"),
        ("empty($m)", "false 1"),
        ("exists($g0)", "false 1"),
        ("empty($g3)", "false 1"),
        ("exists($n/b)", "true 1"),
        ("empty($n/c)", "true 1"),
    ] {
        assert_eq!(value(expr), expected, "{expr}");
    }
}

#[test]
fn one_item_of_another_kind_is_given_without_a_stream() {
    for (expr, expected) in [
        // `count` of a variable, and of other things.
        ("count($e)", "0 1"),
        ("count($o)", "1 1"),
        ("count($m)", "3 1"),
        ("count($g0)", "0 1"),
        ("count($g3)", "3 1"),
        ("count($n/b)", "2 1"),
        ("count(($m, $m))", "6 1"),
        // Concatenation: always one string, even an empty one.
        ("$o || 'x'", "5x 1"),
        ("$s || $o || $s", "abc5abc 1"),
        ("string-length($e || $e)", "0 1"),
        ("count($e || $e)", "1 1"),
        ("$e || $e", " 1"),
        ("$g0 || ''", " 1"),
        // Global variables of no item, one and three.
        ("$g0", "0"),
        ("$g1", "5 1"),
        ("$g3", "1 2 3 3"),
        ("$g1 + 1", "6 1"),
        // Local ones, and what was there before.
        ("$e", "0"),
        ("$o", "5 1"),
        ("$m", "1 2 3 3"),
        ("$o + 1", "6 1"),
        ("abs(-$o)", "5 1"),
        ("upper-case($s)", "ABC 1"),
        // The position and the size of the focus.
        ("$m ! position()", "1 2 3 3"),
        ("$m ! last()", "3 3 3 3"),
        ("$m[position() = last()]", "3 1"),
        ("$m ! (let $p := position() return $p * 10)", "10 20 30 3"),
        ("$m ! (let $p := last() return $p * 10)", "30 30 30 3"),
        (
            "for $x in $m return ($m ! (position() + $x))[last()]",
            "4 5 6 3",
        ),
        // A map: one item, whatever its entries hold.
        ("map:size(map { 'a': $o, 'b': $m, 'c': $e })", "3 1"),
        ("map { 'a': $o, 'b': $m, 'c': $e }?b", "1 2 3 3"),
        ("count(map { 'a': $o, 'b': $m, 'c': $e }?c)", "0 1"),
        ("count(map { 'a': $o })", "1 1"),
        ("map { 'a': $o } instance of map(*)", "true 1"),
        ("map { 1: 'one', 2.5: 'x', 'k': true() }?1", "one 1"),
        (
            "map { xs:QName('local:k'): $m }(xs:QName('local:k'))",
            "1 2 3 3",
        ),
        ("map { $s: $n/b }?abc ! string()", "1 2 2"),
        ("map { $n/b[1]: 'node' }?('1')", "node 1"),
        (
            "let $k := map { 'a': $n/b } return $k?a[2] is $n/b[2]",
            "true 1",
        ),
        ("map { 'a': true(), 'b': false() }?*", "true false 2"),
    ] {
        assert_eq!(value(expr), expected, "{expr}");
    }
}

#[test]
fn errors_are_those_of_the_value() {
    for (expr, code) in [
        // No effective boolean value.
        ("not($m)", "FORG0006"),
        ("boolean($m)", "FORG0006"),
        ("not(($s, $s))", "FORG0006"),
        ("boolean(map { 'a': 1 })", "FORG0006"),
        ("$m and $o", "FORG0006"),
        ("some $x in $m satisfies ($x, $x)", "FORG0006"),
        // Operands that cannot be compared, or are too many.
        ("$o = $s", "XPTY0004"),
        ("$s = $m", "XPTY0004"),
        ("$m eq 1", "XPTY0004"),
        ("$o eq $s", "XPTY0004"),
        ("$m is $n", "XPTY0004"),
        ("$o = map { 'a': 1 }", "FOTY0013"),
        ("map { 'a': 1 } = $o", "FOTY0013"),
        // Map keys.
        ("map { $m: 1 }", "XPTY0004"),
        ("map { $e: 1 }", "XPTY0004"),
        ("map { 'a': 1, 'a': 2 }", "XQDY0137"),
        ("map { 'a': 1, $s: 2, 'abc': 3 }", "XQDY0137"),
        ("map { 1: 1, 1.0: 2 }", "XQDY0137"),
        // Errors of the parts.
        ("$o = (1 idiv 0)", "FOAR0001"),
        ("(1 idiv 0) = $o", "FOAR0001"),
        ("$o = 5 and (1 idiv 0)", "FOAR0001"),
        ("not(1 idiv 0)", "FOAR0001"),
        ("map { 'a': 1 idiv 0 }", "FOAR0001"),
        ("$s || (1 idiv 0)", "FOAR0001"),
        ("$s || $m", "XPTY0004"),
        (
            "$o instance of xs:integer and error(xs:QName('local:mine'))",
            "FOER0000",
        ),
    ] {
        assert_eq!(error(expr), code, "{expr}");
    }
    // No focus: the position and the size are not there.
    assert_eq!(
        err("declare function local:f() { position() }; local:f()"),
        "XPDY0002"
    );
    assert_eq!(
        err("declare function local:f() { last() }; local:f()"),
        "XPDY0002"
    );
    assert_eq!(
        err("declare function local:f() { let $p := position() return $p }; local:f()"),
        "XPDY0002"
    );
    // A variable that depends on itself is still found out.
    assert!(run("declare variable $a := $b; declare variable $b := $a + 1; $a = 1").is_err());
}

#[test]
fn a_comparison_reads_each_side_as_before() {
    for (q, expected) in [
        // The first match ends it: what follows is not compared.
        ("('a', 1) = 'a'", "true"),
        ("let $l := ('a', 1) return $l = 'a'", "true"),
        // The right side is read first, and no value there is false
        // whatever is on the left.
        ("error() = abs(())", "false"),
        ("let $e := () return error() = $e", "false"),
        ("declare variable $g := (); error() = $g", "false"),
        ("error() = string-to-codepoints('')", "false"),
        // One item on the right that is a call, a negation, a node, an
        // array.
        ("(1, 2, 3) = abs(-2)", "true"),
        ("(1, 2, 3) = -2", "false"),
        ("(1, 2, 3) = - (- 3)", "true"),
        ("let $r := <a>2</a> return (1, 2, 3) = $r", "true"),
        ("let $r := <a>x</a> return ('x', 'y') = $r", "true"),
        ("let $r := [7, 2] return (1, 2, 3) = $r", "true"),
        ("let $r := [7, 8] return (1, 2, 3) = $r", "false"),
        ("let $r := [] return (1, 2, 3) = $r", "false"),
        ("declare variable $g := 2; (1, 2, 3) = $g", "true"),
        ("declare variable $g := (7, 2); (1, 2, 3) = $g", "true"),
        ("(1, 2, 3) = string-length('ab')", "true"),
        ("(1, 2, 3) = count((1, 2))", "true"),
        ("('a', 'b') = (if (1 = 1) then 'b' else 'c')", "true"),
        // On the left: one atomic value, a node, an array, a sequence
        // that mixes them.
        ("abs(-2) = (1, 2, 3)", "true"),
        ("let $l := <a>2</a> return $l = (1, 2, 3)", "true"),
        ("let $l := [7, 2] return $l = (1, 2, 3)", "true"),
        (
            "let $l := (<a>9</a>, 7, [8, 2]) return $l = (1, 2, 3)",
            "true",
        ),
        (
            "let $l := (<a>9</a>, 7, [8, 6]) return $l = (1, 2, 3)",
            "false",
        ),
        ("let $l := (7, 2) return $l != 7", "true"),
        ("let $l := (7, 7) return $l != 7", "false"),
        // Untyped values are compared as what stands on the other side.
        ("let $l := <a>2.0</a> return $l = 2", "true"),
        ("let $l := <a>2.0</a> return $l = '2'", "false"),
        (
            "let $l := <a>2.0</a>, $r := <b>2.0</b> return $l = $r",
            "true",
        ),
        (
            "let $l := <a>2.0</a>, $r := <b>2</b> return $l = $r",
            "false",
        ),
        (
            "let $l := <a>2</a> return (<x>7</x>, 3, $l) = abs(xs:untypedAtomic('2'))",
            "true",
        ),
    ] {
        assert_eq!(ok(q), expected, "{q}");
    }
    for (q, code) in [
        ("(1, 'a') = 'a'", "XPTY0004"),
        ("let $l := (1, 'a') return $l = 'a'", "XPTY0004"),
        ("let $r := (1, 'a') return 'a' = $r", "XPTY0004"),
        ("let $l := <a>x</a> return $l = 2", "FORG0001"),
        ("let $r := <a>x</a> return 2 = $r", "FORG0001"),
        ("(1, 2) = abs(xs:untypedAtomic('x'))", "FORG0001"),
        ("let $r := map { 'a': 1 } return (1, 2) = $r", "FOTY0013"),
        ("let $l := (1, map { 'a': 1 }) return $l = 2", "FOTY0013"),
        ("let $l := (2, map { 'a': 1 }) return $l = 2", "FOTY0013"),
    ] {
        // The last of these stops at its match before it meets the map.
        if q.starts_with("let $l := (2, map") {
            assert_eq!(ok(q), "true", "{q}");
        } else {
            assert_eq!(err(q), code, "{q}");
        }
    }
}

#[test]
fn a_condition_reads_what_a_function_returned() {
    // Without a declared type, with one that allows any number of items,
    // and with one of one item at most.
    for ty in ["", " as item()*", " as item()?"] {
        let asked = |body: &str| {
            let q = format!(
                "declare function local:f($n){ty} {{ {body} }}; \
                 (if (local:f(1)) then 'yes' else 'no', \
                  local:f(1) and true(), not(local:f(1)), \
                  (1, 2, 3)[local:f(.)] => count(), \
                  some $x in (1, 2) satisfies local:f($x))"
            );
            run(&q)
        };
        for (body, expected) in [
            ("()", "no false true 0 false"),
            ("$n = 1", "yes true false 1 true"),
            ("$n = 4", "no false true 0 false"),
            ("'x'", "yes true false 3 true"),
            ("''", "no false true 0 false"),
            ("<a/>", "yes true false 3 true"),
            ("0", "no false true 0 false"),
            ("if ($n = 2) then <a/> else ()", "no false true 1 true"),
        ] {
            assert_eq!(asked(body), Ok(expected.to_owned()), "{ty} {body}");
        }
        // A number as a predicate is a position, not a truth value.
        let q = format!("declare function local:f($n){ty} {{ 2 }}; (4, 5, 6)[local:f(.)]");
        assert_eq!(ok(&q), "5", "{q}");
        // Each of the five alone, where one that fails would hide the
        // others.
        let each = |body: &str| {
            [
                "if (local:f(1)) then 'yes' else 'no'",
                "local:f(1) and true()",
                "false() or local:f(1)",
                "not(local:f(1))",
                "boolean(local:f(1))",
                "(1, 2, 3)[local:f(.)] => count()",
                "some $x in (1, 2) satisfies local:f($x)",
                "for $x in (1, 2) where local:f($x) return $x",
            ]
            .map(|asker| {
                run(&format!(
                    "declare function local:f($n){ty} {{ {body} }}; {asker}"
                ))
            })
        };
        let all = |body: &str, code: &str| {
            for answer in each(body) {
                assert_eq!(answer, Err(code.to_owned()), "{ty} {body}");
            }
        };
        if ty != " as item()?" {
            // A node first is true whatever follows; two atomic values
            // have no truth value.
            assert_eq!(
                asked("(<a/>, <b/>, 1)"),
                Ok("yes true false 3 true".to_owned()),
                "{ty}"
            );
            all("(1, 2)", "FORG0006");
            all("('', <a/>)", "FORG0006");
            all("($n, 'x', <a/>)", "FORG0006");
        } else {
            all("(1, 2)", "XPTY0004");
        }
        all("map { 1: 1 }", "FORG0006");
        all("1 idiv 0", "FOAR0001");
    }
    // A built-in call of one item as a condition, as a predicate and
    // under `not`.
    for (q, expected) in [
        ("if (contains('abc', 'b')) then 1 else 0", "1"),
        ("if (starts-with('abc', 'b')) then 1 else 0", "0"),
        ("if (string-length('')) then 1 else 0", "0"),
        ("if (string-length('ab')) then 1 else 0", "1"),
        ("if (upper-case('')) then 1 else 0", "0"),
        ("if (abs(())) then 1 else 0", "0"),
        ("if (count((1, 2)[. gt 5])) then 1 else 0", "0"),
        ("let $v := (1, 2) return if (count($v)) then 1 else 0", "1"),
        ("let $v := () return if (count($v)) then 1 else 0", "0"),
        (
            "let $v := () return if (exists($v) or empty($v)) then 1 else 0",
            "1",
        ),
        ("('abc', 'xbz', 'q')[contains(., 'b')]", "abc xbz"),
        ("('abc', 'xbz', 'q')[not(contains(., 'b'))]", "q"),
        ("('abc', 'xbz', 'q')[string-length(.)]", ""),
        ("('abc', 'xbz', 'q')[string-length(.) - 2]", "abc"),
        ("(<a/>, <b/>)[root(.)] ! name()", "a b"),
        (
            "for $s in ('a', '', 'c') where normalize-space($s) return $s",
            "a c",
        ),
    ] {
        assert_eq!(ok(q), expected, "{q}");
    }
    assert_eq!(err("if (current-date()) then 1 else 0"), "FORG0006");
    assert_eq!(err("if (tokenize('a b')) then 1 else 0"), "FORG0006");
    assert_eq!(
        err("if (map:keys(map { 1: 1, 2: 2 })) then 1 else 0"),
        "FORG0006"
    );
}

#[test]
fn the_body_of_try_and_its_clauses_pass_their_value_on() {
    for (q, expected) in [
        // The body's value, and a clause's, of no item, one and more.
        ("count(try { () } catch * { 1 })", "0"),
        ("try { 7 } catch * { 1 }", "7"),
        ("try { 7, 8 } catch * { 1 }", "7 8"),
        ("count(try { error() } catch * { () })", "0"),
        ("try { error() } catch * { 7 }", "7"),
        ("try { error() } catch * { 7, 8 }", "7 8"),
        (
            "try { error(xs:QName('local:e'), 'said', (4, 5)) } catch * \
          { local-name-from-QName($err:code), $err:description, $err:value }",
            "e said 4 5",
        ),
        // The first clause that catches the error gives the value.
        (
            "try { 1 idiv 0 } catch err:XPTY0004 { 'type' } catch err:FOAR0001 { 'zero' } \
          catch * { 'any' }",
            "zero",
        ),
        // A `try` in a `try`, in a conditional, in a function, in a `let`.
        (
            "try { try { 1 idiv 0 } catch err:XPTY0004 { 'inner' } } catch * { 'outer' }",
            "outer",
        ),
        (
            "try { try { 1 idiv 0 } catch * { 2 idiv 0 } } catch * { 'outer' }",
            "outer",
        ),
        (
            "try { try { 1 idiv 0 } catch * { 'inner' } } catch * { 'outer' }",
            "inner",
        ),
        (
            "declare function local:f($n) { try { 6 idiv $n } catch * { 'none' } }; \
          (local:f(2), local:f(0))",
            "3 none",
        ),
        (
            "declare function local:f($n) { if ($n = 0) then try { 6 idiv $n } catch * { 'none' } \
          else try { 6 idiv $n } catch * { 'never' } }; (local:f(2), local:f(0))",
            "3 none",
        ),
        (
            "for $n in (2, 0, 3) let $v := try { 6 idiv $n } catch * { -1 } return $v",
            "3 -1 2",
        ),
        (
            "let $m := map { 'k': try { error() } catch * { 'v' } } return $m?k",
            "v",
        ),
        // An error in the condition of a conditional is caught as one
        // in a branch is.
        (
            "try { if (1 idiv 0) then 1 else 2 } catch * { 'caught' }",
            "caught",
        ),
        (
            "try { if (1 = 1) then 1 idiv 0 else 2 } catch * { 'caught' }",
            "caught",
        ),
        (
            "try { if (1 = 2) then 1 else (2, 1 idiv 0) } catch * { 'caught' }",
            "caught",
        ),
    ] {
        assert_eq!(ok(q), expected, "{q}");
    }
    // An error of a clause is not caught by the clauses beside it, and
    // one that no clause catches goes on.
    assert_eq!(err("try { error() } catch * { 1 idiv 0 } "), "FOAR0001");
    assert_eq!(
        err("let $x := try { error() } catch * { 1 idiv 0 } return $x"),
        "FOAR0001"
    );
    assert_eq!(
        err("let $x := try { 1 idiv 0 } catch err:XPTY0004 { 1 } return $x"),
        "FOAR0001"
    );
    assert_eq!(
        err("declare function local:f() { try { 1 idiv 0 } catch err:XPTY0004 { 1 } }; local:f()"),
        "FOAR0001"
    );
}

#[test]
fn a_let_and_a_map_entry_take_a_variable_s_sequence() {
    for (q, expected) in [
        (
            "let $a := (1, 2, 3) let $b := $a return ($b, count($b))",
            "1 2 3 3",
        ),
        ("let $a := () let $b := $a return count($b)", "0"),
        ("let $a := <a/> let $b := $a return $b is $a", "true"),
        (
            "let $a := (<a/>, <b/>) let $b := $a return $b[2] is $a[2]",
            "true",
        ),
        (
            "declare variable $g := (<a/>, <b/>); let $b := $g return $b[2] is $g[2]",
            "true",
        ),
        (
            "let $a := (<a/>, <b/>) let $m := map { 'k': $a } return $m?k[2] is $a[2]",
            "true",
        ),
        (
            "let $a := (1, 2) let $b as xs:integer+ := $a return $b",
            "1 2",
        ),
        ("let $a := 1 let $b as xs:integer := $a return $b", "1"),
        (
            "for $i in (1, 2) let $j := $i let $k := $j + 1 return $k",
            "2 3",
        ),
        (
            "let $t := 1 = 1, $f := 1 = 2 return ($t, $f, $t and $f)",
            "true false false",
        ),
        ("let $c := count((1, 2)) return $c", "2"),
    ] {
        assert_eq!(ok(q), expected, "{q}");
    }
    // The declared type of a `let` is checked whichever way the value
    // came.
    for q in [
        "let $a := (1, 2) let $b as xs:integer := $a return $b",
        "let $a := 'x' let $b as xs:integer := $a return $b",
        "let $a := () let $b as xs:integer := $a return $b",
        "let $b as xs:integer := 1 = 1 return $b",
        "let $b as xs:string := count((1, 2)) return $b",
        "let $b as xs:boolean := map { 'a': 1 } return $b",
        "declare variable $g := (1, 2); let $b as xs:integer := $g return $b",
        "let $b as xs:integer := if (1 = 1) then 'x' else 1 return $b",
        "let $b as xs:integer := try { 'x' } catch * { 1 } return $b",
    ] {
        assert_eq!(err(q), "XPTY0004", "{q}");
    }
}

#[test]
fn single_values_count_against_the_memory_limit() {
    // A query over its limit stays stopped, so each run has its own.
    let limited = |q: &str| {
        let dc = DynamicContext {
            interrupt: Interrupt::with_memory_limit(None, None, Some(1 << 20)),
            ..DynamicContext::default()
        };
        run_with(q, &dc)
    };
    // One string of two million characters, made by a call of one item
    // and passed on through each place.
    let big = "string-join((1 to 400000) ! 'abcde')";
    for q in [
        format!("string-length(if (1 = 1) then {big} else ())"),
        format!("string-length(try {{ {big} }} catch * {{ () }})"),
        format!("let $x := {big} return string-length($x)"),
        format!("let $x := 'a' || {big} return string-length($x)"),
        format!("map:size(map {{ 'k': {big} }})"),
        format!("declare function local:f() {{ {big} }}; string-length(local:f())"),
    ] {
        assert!(run(&q).is_ok(), "{q}");
        assert_eq!(limited(&q), Err("LIMT0001".to_owned()), "{q}");
    }
    // One string that is there from the start, so that only passing it
    // on can count it: as the body of `try`, as a branch of a
    // conditional whose other branch has two items, as what a clause
    // gives, and as the value of module code.
    let there = format!("'{}'", "abcde".repeat(300_000));
    for q in [
        format!("let $x := try {{ {there} }} catch * {{ () }} return string-length($x)"),
        format!("let $x := try {{ error() }} catch * {{ {there} }} return string-length($x)"),
        format!("let $x := if (1 = 1) then {there} else (1, 2) return string-length($x)"),
        format!("let $x := if (1 = 2) then (1, 2) else {there} return string-length($x)"),
        format!("map:size(map {{ 'k': try {{ {there} }} catch * {{ () }} }})"),
        format!(
            "declare function local:f($n) {{ if ($n = 1) then {there} else (1, 2) }}; \
             string-length(local:f(1))"
        ),
        format!(
            "declare function local:f() {{ try {{ {there} }} catch * {{ () }} }}; \
             string-length(local:f())"
        ),
        format!(
            "declare function local:g($v) {{ string-length($v) }}; \
             local:g(try {{ {there} }} catch * {{ () }})"
        ),
    ] {
        assert!(run(&q).is_ok(), "{}", &q[..80]);
        assert_eq!(limited(&q), Err("LIMT0001".to_owned()), "{}", &q[..80]);
    }
    // Small values pass under the limit.
    assert_eq!(
        limited("let $x := 1 = 1, $m := map { 'k': count((1, 2)) } return ($x, $m?k)"),
        Ok("true 2".to_owned())
    );
}

#[test]
fn compatibility_mode_leaves_a_call_to_the_general_way() {
    let compatible = DynamicContext {
        xpath1_compatibility: true,
        ..DynamicContext::default()
    };
    let first = |q: &str| run_with(q, &compatible);
    // The answers are the same.
    for (q, expected) in [
        (
            "let $v := (1, 2) return (exists($v), empty($v), count($v))",
            "true false 2",
        ),
        (
            "let $v := () return (exists($v), empty($v), count($v))",
            "false true 0",
        ),
        ("let $v := <a/> let $b := not($v) return $b", "false"),
        ("let $v := '' let $b := boolean($v) return $b", "false"),
        ("let $v := (1, 2) let $c := count($v) return $c + 1", "3"),
        ("let $v := (1, 2) let $b := 1 = $v return $b", "true"),
    ] {
        assert_eq!(first(q), Ok(expected.to_owned()), "{q}");
        assert_eq!(ok(q), expected, "{q}");
    }
    // A built-in function is given its arguments whole there, so an
    // error behind a node is met; without the mode `not` and `boolean`
    // read as far as a condition does.
    for q in [
        "let $b := boolean((<a/>, 1 idiv 0)) return $b",
        "let $b := not((<a/>, 1 idiv 0)) return $b",
        "let $m := map { 'k': boolean((<a/>, 1 idiv 0)) } return $m?k",
    ] {
        assert_eq!(first(q), Err("FOAR0001".to_owned()), "{q}");
        assert!(run(q).is_ok(), "{q}");
    }
}
