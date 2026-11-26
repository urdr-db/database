//! Operators that give at most one item (a literal, a variable bound to
//! one item, the context item, arithmetic, unary minus) are evaluated
//! directly where an operand, a `return` or a `let` asks for them, without
//! a stream of items in between (performance review of 25 Nov 2026,
//! finding Q4, stage 1). The answers and the errors must be those of the
//! general path, so each case here is asked both ways: in a shape the
//! direct path takes, and in one it leaves to the general path.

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

#[test]
fn a_return_of_one_item_gives_what_a_stream_gives() {
    // Direct: the `return` is an addition.
    assert_eq!(ok("for $i in 1 to 3 return $i + 1"), "2 3 4");
    // General: the same value inside a sequence.
    assert_eq!(ok("for $i in 1 to 3 return ($i + 1, $i)"), "2 1 3 2 4 3");
    // A variable of one item, of none, and of two.
    assert_eq!(ok("for $i in 1 to 3 return $i"), "1 2 3");
    assert_eq!(ok("let $e := () for $i in 1 to 3 return $e"), "");
    assert_eq!(ok("let $s := (7, 8) for $i in 1 to 2 return $s"), "7 8 7 8");
    // A tuple that gives nothing is skipped; the next one still comes.
    assert_eq!(ok("for $i in (1, (), 2) return $i + 1"), "2 3");
    assert_eq!(
        ok("for $i in 1 to 4 return (if ($i mod 2 = 0) then () else $i) + 0"),
        "1 3"
    );
    assert_eq!(ok("for $i in 1 to 3 return -$i"), "-1 -2 -3");
    assert_eq!(ok("for $i in 1 to 3 return 5"), "5 5 5");
    assert_eq!(ok("for $i in 1 to 3 return ()"), "");
}

#[test]
fn the_return_stays_lazy() {
    // The second tuple would divide by zero; it is never asked for.
    assert_eq!(ok("(for $i in (1, 0) return 4 idiv $i)[1]"), "4");
    assert_eq!(err("for $i in (1, 0) return 4 idiv $i"), "FOAR0001");
    assert_eq!(ok("head(for $i in (2, 0) return ($i, 4 idiv $i))"), "2");
    assert_eq!(
        ok("exists(for $i in 1 to 1000000000 return $i + 1)"),
        "true"
    );
}

#[test]
fn an_operand_is_one_value_however_it_is_given() {
    // A variable of one item, and the same item through a stream.
    assert_eq!(ok("let $x := 3 return $x + 1"), "4");
    assert_eq!(ok("let $x := (3, 4) return $x[1] + 1"), "4");
    // More than one value is an error either way.
    assert_eq!(err("let $s := (1, 2) return $s + 1"), "XPTY0004");
    assert_eq!(err("(1, 2) + 1"), "XPTY0004");
    assert_eq!(err("let $s := (1, 2) return 1 + $s"), "XPTY0004");
    assert_eq!(err("let $s := (1, 2) return -$s"), "XPTY0004");
    // None gives none, and the other operand is still not an error.
    assert_eq!(ok("let $e := () return count($e + 1)"), "0");
    assert_eq!(ok("let $e := () return count(1 + $e)"), "0");
    assert_eq!(ok("count(() + 1)"), "0");
    assert_eq!(ok("let $e := () return count(-$e)"), "0");
    // The left operand is looked at first: empty ends it before the
    // right one is computed.
    assert_eq!(ok("let $e := () return count($e + (1 idiv 0))"), "0");
    assert_eq!(err("let $e := () return (1 idiv 0) + $e"), "FOAR0001");
}

#[test]
fn other_operands_of_one_value_follow_the_same_rules() {
    // Value comparison.
    assert_eq!(ok("let $x := 3 return $x eq 3"), "true");
    assert_eq!(ok("let $x := (3, 4) return $x[2] gt 3"), "true");
    assert_eq!(ok("let $e := () return count($e eq 3)"), "0");
    assert_eq!(ok("let $e := () return count(3 eq $e)"), "0");
    assert_eq!(err("let $s := (1, 2) return $s eq 1"), "XPTY0004");
    assert_eq!(err("let $s := (1, 2) return 1 eq $s"), "XPTY0004");
    assert_eq!(ok("let $n := <a>x</a> return $n eq 'x'"), "true");
    assert_eq!(ok("(1, 2, 3)[. eq 2]"), "2");
    assert_eq!(
        ok("for $i in 1 to 3 return $i + 1 eq 3"),
        "false true false"
    );
    // String concatenation.
    assert_eq!(ok("let $x := 'a' return $x || 'b' || 1"), "ab1");
    assert_eq!(ok("let $e := () return $e || 'b' || $e"), "b");
    assert_eq!(ok("let $n := <a>x</a> return $n || 1 + 1"), "x2");
    assert_eq!(err("let $s := ('a', 'b') return $s || 'c'"), "XPTY0004");
    assert_eq!(err("('a', 'b') || 'c'"), "XPTY0004");
    // Range bounds.
    assert_eq!(ok("let $a := 2 let $b := 4 return $a to $b"), "2 3 4");
    assert_eq!(ok("let $a := 2 return $a to $a + 1"), "2 3");
    assert_eq!(ok("let $e := () return count($e to 3)"), "0");
    assert_eq!(ok("let $e := () return count(1 to $e)"), "0");
    assert_eq!(ok("let $n := <a>2</a> return 1 to $n"), "1 2");
    assert_eq!(err("let $s := (1, 2) return $s to 3"), "XPTY0004");
    assert_eq!(err("let $x := 1.5 return 1 to $x"), "XPTY0004");
    assert_eq!(err("let $x := 'a' return 1 to $x"), "XPTY0004");
    // Switch operands.
    let pick = |v: &str| {
        ok(&format!(
            "let $x := {v} return switch ($x) case 1 return 'one' case () return 'none' \
             case 1 + 1 return 'two' default return 'other'"
        ))
    };
    assert_eq!(pick("1"), "one");
    assert_eq!(pick("2"), "two");
    assert_eq!(pick("()"), "none");
    assert_eq!(pick("3"), "other");
    assert_eq!(pick("<a>1</a>"), "other");
    assert_eq!(
        err("let $s := (1, 2) return switch ($s) case 1 return 1 default return 2"),
        "XPTY0004"
    );
    assert_eq!(
        err("let $s := (1, 2) return switch (1) case $s return 1 default return 2"),
        "XPTY0004"
    );
}

#[test]
fn a_node_or_an_array_in_a_variable_is_atomized() {
    assert_eq!(ok("let $n := <a>3</a> return $n + 1"), "4");
    assert_eq!(ok("let $n := <a>3</a> return -$n"), "-3");
    assert_eq!(ok("let $a := [5] return $a + 1"), "6");
    assert_eq!(ok("let $a := [] return count($a + 1)"), "0");
    assert_eq!(err("let $a := [1, 2] return $a + 1"), "XPTY0004");
    assert_eq!(err("let $m := map { 1: 2 } return $m + 1"), "FOTY0013");
    assert_eq!(err("let $f := abs#1 return 1 + $f"), "FOTY0013");
    assert_eq!(err("let $n := <a>x</a> return $n + 1"), "FORG0001");
}

#[test]
fn the_context_item_is_an_operand() {
    assert_eq!(ok("(1, 2, 3) ! (. + 1)"), "2 3 4");
    assert_eq!(ok("(1, 2, 3)[. + 1 = 3]"), "2");
    assert_eq!(ok("(<a>1</a>, <a>2</a>) ! (. * 2)"), "2 4");
    assert_eq!(err(". + 1"), "XPDY0002");
    assert_eq!(err("-."), "XPDY0002");
}

#[test]
fn a_let_of_one_value_is_checked_and_bound_as_before() {
    assert_eq!(ok("let $x := 1 + 1 return $x * 2"), "4");
    assert_eq!(ok("let $x := (1 + 1, 5) return $x[1] * 2"), "4");
    assert_eq!(ok("let $x as xs:integer := 1 + 1 return $x"), "2");
    assert_eq!(err("let $x as xs:string := 1 + 1 return $x"), "XPTY0004");
    assert_eq!(ok("let $x as xs:integer? := () + 1 return count($x)"), "0");
    assert_eq!(err("let $x as xs:integer := () + 1 return $x"), "XPTY0004");
    assert_eq!(err("let $x := 1 idiv 0 return 2"), "FOAR0001");
    assert_eq!(ok("for $i in 1 to 3 let $j := $i * $i return $j"), "1 4 9");
    assert_eq!(
        ok("for $i in 1 to 2 let $j := $i let $k := () return ($j, $k)"),
        "1 2"
    );
}

#[test]
fn integers_take_the_short_path_to_the_same_answers() {
    assert_eq!(ok("2 + 3"), "5");
    assert_eq!(ok("2 - 3"), "-1");
    assert_eq!(ok("2 * 3"), "6");
    assert_eq!(ok("7 idiv 2"), "3");
    assert_eq!(ok("-7 idiv 2"), "-3");
    assert_eq!(ok("7 mod -2"), "1");
    assert_eq!(ok("-7 mod 2"), "-1");
    assert_eq!(ok("5 div 2"), "2.5");
    assert_eq!(ok("6 div 2"), "3");
    assert_eq!(ok("(6 div 2) instance of xs:decimal"), "true");
    assert_eq!(ok("(6 div 2) instance of xs:integer"), "false");
    assert_eq!(err("1 idiv 0"), "FOAR0001");
    assert_eq!(err("1 mod 0"), "FOAR0001");
    assert_eq!(err("1 div 0"), "FOAR0001");
    // Past 64 bits the integers go on.
    assert_eq!(ok("9223372036854775807 + 1"), "9223372036854775808");
    assert_eq!(ok("-9223372036854775807 - 2"), "-9223372036854775809");
    assert_eq!(
        ok("4294967296 * 4294967296 * 4294967296"),
        "79228162514264337593543950336"
    );
    // Subtypes of xs:integer give xs:integer.
    assert_eq!(ok("(xs:int(2) + xs:int(3)) instance of xs:integer"), "true");
    assert_eq!(ok("(xs:int(2) + xs:int(3)) instance of xs:int"), "false");
    assert_eq!(ok("xs:short(2) * xs:unsignedByte(3)"), "6");
    // Other numbers, and untyped values, go the long way as before.
    assert_eq!(ok("2 + 0.5"), "2.5");
    assert_eq!(ok("2 + 1e0"), "3");
    assert_eq!(ok("(2 + 1e0) instance of xs:double"), "true");
    assert_eq!(
        ok("(xs:untypedAtomic('2') + 1) instance of xs:double"),
        "true"
    );
    assert_eq!(err("'2' + 1"), "XPTY0004");
    assert_eq!(err("2 + true()"), "XPTY0004");
}

#[test]
fn compatibility_mode_keeps_its_own_rules() {
    let dc = DynamicContext {
        xpath1_compatibility: true,
        ..DynamicContext::default()
    };
    let ok = |q: &str| run_with(q, &dc).unwrap_or_else(|e| panic!("{q}: {e}"));
    // An empty operand is NaN, a sequence is its first item, a string
    // is converted to a number.
    assert_eq!(ok("for $i in 1 to 2 return $i + ()"), "NaN NaN");
    assert_eq!(ok("for $i in 1 to 2 return -()"), "NaN NaN");
    assert_eq!(ok("let $s := (1, 2) return $s + 1"), "2");
    assert_eq!(ok("let $s := '3' return $s + 1"), "4");
    assert_eq!(ok("let $s := '3' return -$s"), "-3");
}

#[test]
fn a_let_of_one_value_counts_against_the_memory_limit() {
    let limited = |bytes: usize| DynamicContext {
        interrupt: Interrupt::with_memory_limit(None, None, Some(bytes)),
        ..DynamicContext::default()
    };
    let q = "let $x := 1 + 1 return 0";
    assert_eq!(run_with(q, &limited(1 << 20)).unwrap(), "0");
    // The bound value itself does not fit; nor does it as a stream.
    assert_eq!(run_with(q, &limited(8)).unwrap_err(), "LIMT0001");
    assert_eq!(
        run_with("let $x := (1 + 1, 2) return 0", &limited(8)).unwrap_err(),
        "LIMT0001"
    );
}
