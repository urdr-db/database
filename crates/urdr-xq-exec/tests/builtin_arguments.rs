//! A call of a built-in function converts its arguments by the function's
//! parameter types, which are worked out once per function instead of
//! being searched for by name on every call, and an argument that is one
//! value is passed without a stream of items (performance review of
//! 25 Nov 2026, finding Q4, stage 3). The answers and the errors must not
//! depend on how an argument is given, so each case here is asked with a
//! single value the direct path takes and with the same value in a shape
//! it leaves to the general path.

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

/// The answer of `call` with `$x` bound to `value`, asked twice: with
/// `$x` as the argument (one value, direct), and with `($x, ())[1]` or
/// the whole of a sequence (general). Both must agree.
fn both(value: &str, call: &str) -> Result<String, String> {
    let direct = run(&format!("let $x := {value} return {call}"));
    let general = run(&format!(
        "let $x := {value} return {}",
        call.replace("$x", "($x, ())[position() < 9]")
    ));
    assert_eq!(direct, general, "{call} with $x := {value}");
    direct
}

fn ok(value: &str, call: &str) -> String {
    both(value, call).unwrap_or_else(|e| panic!("{call} with {value}: {e}"))
}

fn err(value: &str, call: &str) -> String {
    match both(value, call) {
        Ok(v) => panic!("{call} with {value}: no error, but {v}"),
        Err(e) => e,
    }
}

#[test]
fn a_single_argument_gives_what_a_sequence_of_one_gives() {
    assert_eq!(ok("-3", "abs($x)"), "3");
    assert_eq!(ok("-3.5", "abs($x)"), "3.5");
    assert_eq!(ok("()", "count(abs($x))"), "0");
    assert_eq!(ok("'abc'", "string-length($x)"), "3");
    assert_eq!(ok("'abc'", "upper-case($x)"), "ABC");
    assert_eq!(ok("()", "upper-case($x)"), "");
    assert_eq!(ok("2", "substring('abcd', $x)"), "bcd");
    assert_eq!(ok("2", "substring('abcd', $x, $x)"), "bc");
    assert_eq!(ok("2.5", "round($x)"), "3");
    assert_eq!(ok("2", "round(3.14159, $x)"), "3.14");
    assert_eq!(ok("'b'", "contains('abc', $x)"), "true");
    assert_eq!(ok("<a>7</a>", "string($x)"), "7");
    assert_eq!(ok("<a>7</a>", "name($x)"), "a");
    assert_eq!(ok("3", "$x ! abs(. - 5)"), "2");
    assert_eq!(ok("3", "abs(-$x)"), "3");
    assert_eq!(ok("3", "abs($x - 5)"), "2");
    assert_eq!(ok("3", "math:sqrt($x * $x * $x * 3)"), "9");
    assert_eq!(ok("'k'", "map:get(map { 'k': 1 }, $x)"), "1");
    assert_eq!(ok("2", "array:get([4, 5, 6], $x)"), "5");
}

#[test]
fn an_untyped_argument_is_cast_to_the_parameter_s_type() {
    // A numeric parameter takes a double, an integer one an integer.
    assert_eq!(ok("xs:untypedAtomic('-3')", "abs($x)"), "3");
    assert_eq!(
        ok("xs:untypedAtomic('-3')", "abs($x) instance of xs:double"),
        "true"
    );
    assert_eq!(ok("<a>-3</a>", "abs($x)"), "3");
    assert_eq!(ok("<a>2</a>", "substring('abcd', $x)"), "bcd");
    assert_eq!(ok("<a>65</a>", "codepoints-to-string($x)"), "A");
    assert_eq!(err("<a>x</a>", "abs($x)"), "FORG0001");
    assert_eq!(err("xs:untypedAtomic('x')", "round($x)"), "FORG0001");
    assert_eq!(err("<a>1.5</a>", "codepoints-to-string($x)"), "FORG0001");
    // A string parameter keeps it, and takes a URI.
    assert_eq!(ok("xs:untypedAtomic('ab')", "string-length($x)"), "2");
    assert_eq!(ok("<a>ab</a>", "upper-case($x)"), "AB");
    assert_eq!(ok("xs:anyURI('ab')", "string-length($x)"), "2");
    // What is typed already is not cast.
    assert_eq!(ok("-3", "abs($x) instance of xs:integer"), "true");
    assert_eq!(ok("xs:float(-3)", "abs($x) instance of xs:float"), "true");
    // A parameter of any atomic type, or any item, keeps it.
    assert_eq!(
        ok(
            "xs:untypedAtomic('1')",
            "data($x) instance of xs:untypedAtomic"
        ),
        "true"
    );
    assert_eq!(ok("xs:untypedAtomic('a')", "concat($x, 1)"), "a1");
    assert_eq!(
        ok("xs:untypedAtomic('1')", "count(distinct-values(($x, 1)))"),
        "2"
    );
}

#[test]
fn an_argument_of_the_wrong_type_is_an_error_either_way() {
    assert_eq!(err("3", "string-length($x)"), "XPTY0004");
    assert_eq!(err("3", "upper-case($x)"), "XPTY0004");
    assert_eq!(
        err("xs:date('2020-01-01')", "contains('a', $x)"),
        "XPTY0004"
    );
    assert_eq!(err("'a'", "abs($x)"), "XPTY0004");
    assert_eq!(err("true()", "round($x)"), "XPTY0004");
    assert_eq!(err("map {}", "string-length($x)"), "FOTY0013");
    // More than one item where one is expected.
    assert_eq!(
        run("let $s := (1, 2) return abs($s)").unwrap_err(),
        "XPTY0004"
    );
    assert_eq!(
        run("let $s := ('a', 'b') return string-length($s)").unwrap_err(),
        "XPTY0004"
    );
    // An error in computing the argument is the argument's.
    assert_eq!(
        run("for $z in (0, 0) return abs(1 idiv $z)").unwrap_err(),
        "FOAR0001"
    );
    assert_eq!(
        run("for $z in (0, 0) return abs((1 idiv $z, 2)[1])").unwrap_err(),
        "FOAR0001"
    );
    // No context item for an argument that is `.`.
    assert_eq!(run("abs(.)").unwrap_err(), "XPDY0002");
}

#[test]
fn every_number_of_arguments_has_its_own_rules() {
    // `round#1` and `round#2`, `substring#2` and `substring#3`.
    assert_eq!(ok("<a>2.567</a>", "round($x)"), "3");
    assert_eq!(ok("<a>2</a>", "round(2.567, $x)"), "2.57");
    assert_eq!(err("<a>x</a>", "round(2.567, $x)"), "FORG0001");
    assert_eq!(ok("<a>2</a>", "substring('abcd', 2, $x)"), "bc");
    // `concat` takes any number of arguments, of any atomic type.
    assert_eq!(ok("1", "concat($x, 'a')"), "1a");
    assert_eq!(
        ok("1", "concat($x, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, <a>12</a>)"),
        "123456789101112"
    );
    assert_eq!(
        err("map {}", "concat(1, 2, 3, 4, 5, 6, 7, 8, 9, $x)"),
        "FOTY0013"
    );
    // A function of Urdr's own, which the catalog does not list.
    assert_eq!(
        ok("<a/>", "count(urdr:in-scope-namespaces($x)) ge 0"),
        "true"
    );
}

#[test]
fn a_function_item_of_a_built_in_follows_the_same_rules() {
    assert_eq!(ok("<a>-3</a>", "abs#1($x)"), "3");
    assert_eq!(ok("<a>-3</a>", "let $f := abs#1 return $f($x)"), "3");
    assert_eq!(
        err("3", "let $f := string-length#1 return $f($x)"),
        "XPTY0004"
    );
    assert_eq!(ok("(-1, <a>-2</a>)", "for-each($x, abs#1)"), "1 2");
    assert_eq!(
        run("let $x := (-1, <a>-2</a>) return for-each($x, abs#1)").unwrap(),
        "1 2"
    );
}

#[test]
fn compatibility_mode_converts_first() {
    let dc = DynamicContext {
        xpath1_compatibility: true,
        ..DynamicContext::default()
    };
    let ok = |q: &str| run_with(q, &dc).unwrap_or_else(|e| panic!("{q}: {e}"));
    // A number where a string is expected, and the first of a sequence.
    assert_eq!(ok("let $x := 123 return string-length($x)"), "3");
    assert_eq!(ok("let $x := ('ab', 'c') return string-length($x)"), "2");
    assert_eq!(ok("let $x := '4' return abs(-$x)"), "4");
    assert_eq!(
        run("let $x := 123 return string-length($x)").unwrap_err(),
        "XPTY0004"
    );
}

#[test]
fn a_single_argument_counts_against_the_memory_limit() {
    let limited = |bytes: usize| DynamicContext {
        interrupt: Interrupt::with_memory_limit(None, None, Some(bytes)),
        ..DynamicContext::default()
    };
    let big = "x".repeat(50_000);
    for q in [
        format!("string-length('{big}')"),
        format!("string-length(('{big}', ())[1])"),
    ] {
        assert_eq!(run_with(&q, &limited(1 << 20)).unwrap(), "50000");
        assert_eq!(run_with(&q, &limited(10_000)).unwrap_err(), "LIMT0001");
    }
}
