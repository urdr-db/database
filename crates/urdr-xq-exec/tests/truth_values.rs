//! A condition (`if`, `and`, `or`, `where`, a quantifier, a predicate
//! that is never a number) asks for one truth value, and a comparison, a
//! forward step or an operator of one item gives it without a stream of
//! items in between (performance review of 25 Nov 2026, finding Q4,
//! stage 2). The answers and the errors must be those of the general
//! path, so each case here is asked both ways: in a shape the direct path
//! takes, and in one it leaves to the general path.

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, Interrupt, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

/// Three `a` in two groups, two of them with an `id`, one with a child.
const DOC: &str = "let $d := <r><s><a id='1'/><a/></s><s><a id='3' n='2'><b/></a></s></r> return ";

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

fn ok(q: &str) -> String {
    run(q).unwrap_or_else(|e| panic!("{q}: {e}"))
}

fn err(q: &str) -> String {
    match run(q) {
        Ok(v) => panic!("{q}: no error, but {v}"),
        Err(e) => e,
    }
}

/// `q` after the declaration of `$d` ([`DOC`]).
fn doc(q: &str) -> String {
    ok(&format!("{DOC}{q}"))
}

#[test]
fn a_step_as_a_predicate_asks_whether_a_node_is_there() {
    // Direct: a forward step without predicates.
    assert_eq!(doc("$d/s/a[@id]/@id/string()"), "1 3");
    assert_eq!(doc("count($d/s/a[b])"), "1");
    assert_eq!(doc("count($d/s/a[@*])"), "2");
    assert_eq!(doc("count($d/s[descendant::b])"), "1");
    assert_eq!(doc("count($d/s/a[following-sibling::a])"), "1");
    assert_eq!(doc("count($d/s/a[self::a])"), "3");
    assert_eq!(doc("count($d/s/a[zz])"), "0");
    // General: the same question through a function, a step with a
    // predicate of its own, a path, and a reverse step.
    assert_eq!(doc("$d/s/a[exists(@id)]/@id/string()"), "1 3");
    assert_eq!(doc("count($d/s/a[@id[. != '']])"), "2");
    assert_eq!(doc("count($d/s/a[b/..])"), "1");
    assert_eq!(doc("count($d/s/a[preceding-sibling::a])"), "1");
    assert_eq!(doc("count($d//b[parent::a])"), "1");
    assert_eq!(doc("count($d//b[ancestor::s])"), "1");
    // A step gives nodes whatever they hold: `n` is 2, and no position.
    assert_eq!(doc("count($d/s/a[@n])"), "1");
    assert_eq!(doc("count($d/s/a[xs:integer(@n)])"), "0");
}

#[test]
fn a_predicate_on_a_descendant_step_keeps_its_grouping() {
    // Neither a number nor a position: tested alike in any grouping.
    assert_eq!(doc("$d//a[@id]/@id/string()"), "1 3");
    assert_eq!(doc("count($d//a[b])"), "1");
    assert_eq!(doc("count($d//*[@id])"), "2");
    assert_eq!(doc("count($d//a[@id][b])"), "1");
    assert_eq!(doc("count($d//a[@id = '3'])"), "1");
    // A position counts among the children of each parent.
    assert_eq!(doc("$d//a[1]/@id/string()"), "1 3");
    assert_eq!(doc("$d//a[@id][1]/@id/string()"), "1 3");
    assert_eq!(doc("count($d//a[1][@id])"), "2");
    assert_eq!(doc("count($d//a[2])"), "1");
    assert_eq!(doc("count($d//a[2][@id])"), "0");
    assert_eq!(doc("$d//a[@id][last()]/@id/string()"), "1 3");
    assert_eq!(doc("count($d//a[last()])"), "2");
    assert_eq!(doc("count($d//a[position() = 2])"), "1");
    assert_eq!(doc("($d//a[@id])[1]/@id/string()"), "1");
    assert_eq!(doc("($d//a[@id])[last()]/@id/string()"), "3");
    // A position inside the predicate is the inner step's own.
    assert_eq!(doc("count($d//s[a[2]])"), "1");
    assert_eq!(doc("count($d//s[a[last()][@id]])"), "1");
}

#[test]
fn a_predicate_that_may_be_a_number_is_still_one() {
    assert_eq!(ok("(1, 2, 3)[.]"), "1 2 3");
    assert_eq!(ok("(0, 1, 5)[.]"), "");
    assert_eq!(ok("('a', '', 'c')[.]"), "a c");
    assert_eq!(ok("(4, 5, 6)[2]"), "5");
    assert_eq!(ok("(4, 5, 6)[1 + 1]"), "5");
    assert_eq!(ok("let $n := 3 return (4, 5, 6)[$n]"), "6");
    assert_eq!(ok("(4, 5, 6)[position() = (1, 3)]"), "4 6");
    assert_eq!(ok("(4, 5, 6)[position() = last()]"), "6");
    assert_eq!(ok("(4, 5, 6)[position() eq 2]"), "5");
    assert_eq!(ok("(4, 5, 6)[position() > 1 and . < 6]"), "5");
}

#[test]
fn a_step_needs_a_node_wherever_it_is_asked() {
    // As a predicate, as an operand of a comparison, as a condition.
    assert_eq!(err("for $x in (1, 2) return $x[@id]"), "XPTY0020");
    assert_eq!(err("for $x in (1, 2) return $x[exists(@id)]"), "XPTY0020");
    assert_eq!(err("for $x in (1, 2) return $x[@id = 'a']"), "XPTY0020");
    assert_eq!(
        err("for $x in (1, 2) return $x[@id = ('a', 'b')]"),
        "XPTY0020"
    );
    assert_eq!(err("for $x in (1, 2) return $x[a and b]"), "XPTY0020");
    assert_eq!(
        err("for $x in (1, 2) return $x ! (if (a) then 1 else 2)"),
        "XPTY0020"
    );
    // No context item at all.
    assert_eq!(err("if (a) then 1 else 2"), "XPDY0002");
    assert_eq!(err("if (exists(a)) then 1 else 2"), "XPDY0002");
    assert_eq!(err("a = 'x'"), "XPDY0002");
    assert_eq!(err("a and b"), "XPDY0002");
    assert_eq!(err("a or b"), "XPDY0002");
    assert_eq!(err("for $i in 1 to 2 where a return $i"), "XPDY0002");
    assert_eq!(err("some $i in 1 to 2 satisfies a"), "XPDY0002");
}

#[test]
fn a_condition_of_one_item_is_true_or_false_as_a_stream_is() {
    let truth = |v: &str| ok(&format!("let $x := {v} return if ($x) then 'y' else 'n'"));
    let general = |v: &str| {
        ok(&format!(
            "let $x := {v} return if (($x, ())[1]) then 'y' else 'n'"
        ))
    };
    for (value, want) in [
        ("()", "n"),
        ("0", "n"),
        ("7", "y"),
        ("0.0", "n"),
        ("0.5", "y"),
        ("number('x')", "n"),
        ("-0e0", "n"),
        ("''", "n"),
        ("'a'", "y"),
        ("'false'", "y"),
        ("xs:untypedAtomic('')", "n"),
        ("xs:untypedAtomic('0')", "y"),
        ("xs:anyURI('')", "n"),
        ("true()", "y"),
        ("false()", "n"),
        ("<a/>", "y"),
    ] {
        assert_eq!(truth(value), want, "{value}");
        assert_eq!(general(value), want, "{value}, general");
    }
    // Arithmetic and the context item.
    assert_eq!(
        ok("for $i in 1 to 3 return if ($i - 2) then 'y' else 'n'"),
        "y n y"
    );
    assert_eq!(ok("(0, 1, '') ! (if (.) then 'y' else 'n')"), "n y n");
    // What has no truth value is an error either way.
    for value in [
        "xs:date('2020-01-01')",
        "xs:QName('a')",
        "map {}",
        "[1]",
        "true#0",
    ] {
        let q = format!("let $x := {value} return if ($x) then 1 else 2");
        assert_eq!(err(&q), "FORG0006", "{value}");
        let q = format!("let $x := {value} return if (($x, ())[1]) then 1 else 2");
        assert_eq!(err(&q), "FORG0006", "{value}, general");
    }
    // Two atomic values have none; a node first is true whatever follows.
    assert_eq!(
        err("let $s := (1, 2) return if ($s) then 1 else 2"),
        "FORG0006"
    );
    assert_eq!(err("if ((1, 2)) then 1 else 2"), "FORG0006");
    assert_eq!(
        ok("let $s := (<a/>, 1) return if ($s) then 'y' else 'n'"),
        "y"
    );
    assert_eq!(
        err("let $s := (1, <a/>) return if ($s) then 'y' else 'n'"),
        "FORG0006"
    );
}

#[test]
fn and_and_or_stop_at_the_first_answer() {
    let q = |cond: &str| format!("for $z in (0, 1) return ({cond})");
    assert_eq!(ok(&q("$z = 1 and 1 idiv $z = 1")), "false true");
    assert_eq!(ok(&q("$z = 0 or 1 idiv $z = 1")), "true true");
    assert_eq!(err(&q("$z = 0 and 1 idiv $z = 1")), "FOAR0001");
    assert_eq!(err(&q("$z = 1 or 1 idiv $z = 1")), "FOAR0001");
    // The same through operands that are not comparisons.
    assert_eq!(ok(&q("$z and 1 idiv $z")), "false true");
    assert_eq!(ok(&q("not($z) or 1 idiv $z")), "true true");
    assert_eq!(err(&q("not($z) and 1 idiv $z")), "FOAR0001");
    // Nested, with steps.
    assert_eq!(doc("count($d//a[@id and (b or @zz)])"), "1");
    assert_eq!(doc("count($d//a[@id or b])"), "2");
    assert_eq!(doc("count($d//a[not(@id) or b])"), "2");
    assert_eq!(doc("count($d//a[(@id, b) and true()])"), "2");
    // An operand without a truth value.
    assert_eq!(
        err("for $i in 1 to 2 return ($i = 1 and (1, 2))"),
        "FORG0006"
    );
    assert_eq!(
        ok("for $i in 1 to 2 return ($i = 3 and (1, 2))"),
        "false false"
    );
}

#[test]
fn a_value_comparison_of_nothing_is_false_as_a_condition() {
    assert_eq!(
        ok("let $e := () return if ($e eq 1) then 'y' else 'n'"),
        "n"
    );
    assert_eq!(ok("let $e := () return count($e eq 1)"), "0");
    assert_eq!(ok("let $e := () return ($e eq 1) or true()"), "true");
    assert_eq!(ok("let $e := () return ($e eq 1) and true()"), "false");
    assert_eq!(ok("(1, 2, 3)[. eq 2]"), "2");
    assert_eq!(ok("let $e := () return count((1, 2, 3)[$e eq .])"), "0");
    assert_eq!(doc("count($d//a[@id eq '3'])"), "1");
    assert_eq!(doc("count($d//a[@zz eq '3'])"), "0");
    assert_eq!(
        err("let $s := (1, 2) return (1, 2, 3)[$s eq .]"),
        "XPTY0004"
    );
    assert_eq!(err("(1, 2, 3)[. eq 'a']"), "XPTY0004");
    assert_eq!(ok("for $i in 1 to 4 where $i gt 2 return $i"), "3 4");
    assert_eq!(ok("every $i in 1 to 4 satisfies $i ge 1"), "true");
}

#[test]
fn where_quantifiers_and_windows_ask_the_same_question() {
    // `where`: a comparison, a number, a step, a sequence.
    assert_eq!(ok("for $i in 1 to 5 where $i = (2, 4) return $i"), "2 4");
    assert_eq!(ok("for $i in 1 to 5 where $i mod 2 return $i"), "1 3 5");
    assert_eq!(
        ok("for $i in 1 to 5 where ($i mod 2, ())[1] return $i"),
        "1 3 5"
    );
    assert_eq!(
        doc("for $a in $d//a where $a/@id return string($a/@id)"),
        "1 3"
    );
    assert_eq!(
        doc("for $s in $d/s return $s/(for $i in 1 to 2 where b return $i)"),
        ""
    );
    assert_eq!(
        doc("for $s in $d/s return $s/(for $i in 1 to 2 where a return $i)"),
        "1 2 1 2"
    );
    assert_eq!(err("for $i in 1 to 2 where (1, 2) return $i"), "FORG0006");
    // Quantifiers.
    assert_eq!(ok("some $i in 1 to 3 satisfies $i = 2"), "true");
    assert_eq!(ok("every $i in 1 to 3 satisfies $i = 2"), "false");
    assert_eq!(ok("every $i in (1, 2) satisfies $i"), "true");
    assert_eq!(ok("every $i in (1, 0) satisfies $i"), "false");
    assert_eq!(doc("some $a in $d//a satisfies $a/@n"), "true");
    assert_eq!(doc("every $a in $d//a satisfies $a/@id"), "false");
    assert_eq!(doc("$d/s ! (some $i in 1 to 2 satisfies b)"), "false false");
    assert_eq!(doc("$d/s ! (some $i in 1 to 2 satisfies a)"), "true true");
    assert_eq!(err("some $i in 1 to 2 satisfies (1, 2)"), "FORG0006");
    // A window's conditions.
    assert_eq!(
        ok(
            "for tumbling window $w in 1 to 6 start when true() end $e when $e mod 3 = 0 return sum($w)"
        ),
        "6 15"
    );
    assert_eq!(
        ok(
            "for tumbling window $w in (1, 2, 0, 3, 4, 0) start when true() end $e when not($e) return sum($w)"
        ),
        "3 7"
    );
    assert_eq!(
        ok("for tumbling window $w in (1, 2, 0, 3) start $s when $s return count($w)"),
        "1 2 1"
    );
}

#[test]
fn a_general_comparison_reads_each_side_as_before() {
    // The right side: a literal, a variable of one value, of several, a
    // sequence, a path.
    assert_eq!(doc("count($d//a[@id = '3'])"), "1");
    assert_eq!(doc("let $k := '3' return count($d//a[@id = $k])"), "1");
    assert_eq!(
        doc("let $k := ('1', '3') return count($d//a[@id = $k])"),
        "2"
    );
    assert_eq!(doc("count($d//a[@id = ('3', '9')])"), "1");
    assert_eq!(doc("count($d//a[@id = $d//a/@n])"), "0");
    assert_eq!(doc("count($d//a[@n = $d//a/@n])"), "1");
    assert_eq!(doc("let $k := () return count($d//a[@id = $k])"), "0");
    assert_eq!(
        doc("let $k := $d//a[1]/@id return count($d//a[@id = $k])"),
        "2"
    );
    // The left side: a step, a step with a predicate, a path, a reverse
    // step, the context item, a variable, a sequence.
    assert_eq!(doc("count($d//a[@id[. != ''] = '3'])"), "1");
    assert_eq!(doc("count($d//b[../@id = '3'])"), "1");
    assert_eq!(doc("count($d//b[parent::a = ''])"), "1");
    assert_eq!(doc("count($d//s[a/@id = '1'])"), "1");
    assert_eq!(doc("count($d//s[* = ''])"), "2");
    assert_eq!(ok("(1, 2, 3)[. = 2]"), "2");
    assert_eq!(ok("(1, 2, 3)[. = (2, 3)]"), "2 3");
    assert_eq!(ok("for $i in 1 to 3 where $i = 2 return $i"), "2");
    assert_eq!(ok("let $s := (1, 2) return $s = 2"), "true");
    assert_eq!(ok("(1, 2) = 2"), "true");
    assert_eq!(ok("let $e := () return $e = 2"), "false");
    assert_eq!(ok("let $e := () return 2 = $e"), "false");
    // Any pair that compares true is enough, so both can hold.
    let two = "let $p := <p><c>1</c><c>2</c></p> return ";
    assert_eq!(
        ok(&format!("{two}($p[c = '2'], $p[c != '2']) ! name()")),
        "p p"
    );
    assert_eq!(ok(&format!("{two}count($p[c = '3'])")), "0");
    assert_eq!(ok(&format!("{two}count($p[c = ('0', '2')])")), "1");
    assert_eq!(ok(&format!("{two}count($p[c > 1])")), "1");
    assert_eq!(ok(&format!("{two}count($p[c > 2])")), "0");
}

#[test]
fn an_untyped_operand_takes_the_type_of_the_other() {
    let d = "let $p := <p><a v='3.0'/><a v='x'/><a v='3'/></p> return ";
    // A string compares as a string, a number as a double.
    assert_eq!(ok(&format!("{d}count($p/a[@v = '3'])")), "1");
    assert_eq!(ok(&format!("{d}count($p/a[1][@v = 3])")), "1");
    assert_eq!(ok(&format!("{d}count($p/a[3][@v = 3])")), "1");
    assert_eq!(ok(&format!("{d}count($p/a[1][@v = (3, 4)])")), "1");
    assert_eq!(
        ok(&format!("{d}let $n := 3 return count($p/a[1][@v = $n])")),
        "1"
    );
    // What is not a number cannot be compared with one.
    assert_eq!(err(&format!("{d}$p/a[@v = 3]")), "FORG0001");
    assert_eq!(err(&format!("{d}$p/a[@v = (3, 4)]")), "FORG0001");
    assert_eq!(
        err(&format!("{d}let $n := 3 return $p/a[@v = $n]")),
        "FORG0001"
    );
    // Two untyped values compare as strings.
    assert_eq!(ok(&format!("{d}count($p/a[@v = $p/a[3]/@v])")), "1");
    // Values of types that do not compare.
    assert_eq!(err("(1, 2)[. = 'a']"), "XPTY0004");
    assert_eq!(err("let $s := 'a' return (1, 2)[. = $s]"), "XPTY0004");
    assert_eq!(err("(1, 2)[. = ('a', 'b')]"), "XPTY0004");
}

#[test]
fn the_right_side_is_computed_first_and_the_left_only_as_far_as_needed() {
    // Nothing on the right: the left is never asked, so its error is
    // never raised.
    assert_eq!(
        ok("for $z in (0, 0) return (1 idiv $z = ())"),
        "false false"
    );
    assert_eq!(err("for $z in (0, 0) return (1 idiv $z = 1)"), "FOAR0001");
    // An error on the right comes before one on the left.
    assert_eq!(
        err("for $z in (0, 0) return (xs:integer('x') = 1 idiv $z)"),
        "FOAR0001"
    );
    // The first match ends it.
    assert_eq!(
        ok("for $z in (0, 0) return ((1, 1 idiv $z) = 1)"),
        "true true"
    );
    assert_eq!(
        err("for $z in (0, 0) return ((2, 1 idiv $z) = 1)"),
        "FOAR0001"
    );
}

#[test]
fn the_right_side_counts_against_the_memory_limit() {
    let limited = |bytes: usize| DynamicContext {
        interrupt: Interrupt::with_memory_limit(None, None, Some(bytes)),
        ..DynamicContext::default()
    };
    let big = "x".repeat(50_000);
    // Taken as it is (a literal), and collected (a sequence).
    for q in [
        format!("for $i in 1 to 3 where string($i) = '{big}' return $i"),
        format!("for $i in 1 to 3 where string($i) = ('{big}', 'b') return $i"),
    ] {
        assert_eq!(run_with(&q, &limited(1 << 20)).unwrap(), "");
        assert_eq!(run_with(&q, &limited(10_000)).unwrap_err(), "LIMT0001");
    }
}

#[test]
fn compatibility_mode_keeps_its_own_rules() {
    let dc = DynamicContext {
        xpath1_compatibility: true,
        ..DynamicContext::default()
    };
    let ok = |q: &str| run_with(q, &dc).unwrap_or_else(|e| panic!("{q}: {e}"));
    // A string and a number compare as numbers.
    assert_eq!(
        ok("for $i in 1 to 2 return if ('1' = $i) then 'y' else 'n'"),
        "y n"
    );
    assert_eq!(ok("('1', '2', '3')[. = 2]"), "2");
    assert_eq!(ok("for $i in 1 to 3 where '2' = $i return $i"), "2");
    assert_eq!(
        ok("for $i in 1 to 3 return ($i = '2' or $i = '3')"),
        "false true true"
    );
    assert_eq!(err("for $i in 1 to 2 return ('1' = $i)"), "XPTY0004");
}

#[test]
fn not_and_boolean_ask_the_same_question_of_their_argument() {
    // As a condition, as a predicate, and as a value.
    assert_eq!(doc("$d//a[not(@id)]/count(preceding-sibling::a)"), "1");
    assert_eq!(doc("count($d//a[not(@id = '3')])"), "2");
    assert_eq!(doc("count($d//a[boolean(@id)])"), "2");
    assert_eq!(doc("count($d//a[not(not(b))])"), "1");
    assert_eq!(doc("count($d//a[not(@id) and not(b)])"), "1");
    assert_eq!(doc("$d//a ! not(@id)"), "false true false");
    assert_eq!(doc("$d//a ! boolean(b)"), "false false true");
    assert_eq!(
        ok("for $i in (0, 1, 2) return if (not($i)) then 'y' else 'n'"),
        "y n n"
    );
    assert_eq!(ok("for $i in (0, 1, 2) where not($i - 1) return $i"), "1");
    assert_eq!(
        ok("for $s in ('', 'a') return (not($s), boolean($s))"),
        "true false false true"
    );
    assert_eq!(
        ok("let $e := () return (not($e), boolean($e))"),
        "true false"
    );
    assert_eq!(
        ok("(not(()), boolean(()), not(<a/>), boolean((<a/>, 1)))"),
        "true false false true"
    );
    // A predicate that is `not` or `boolean` of a number is not a position.
    assert_eq!(ok("(4, 5, 6)[boolean(2)]"), "4 5 6");
    assert_eq!(ok("(4, 5, 6)[not(0)]"), "4 5 6");
    assert_eq!(ok("count((4, 5, 6)[not(2)])"), "0");
    // What has no truth value is an error wherever the call stands.
    for call in ["not", "boolean"] {
        for value in ["(1, 2)", "xs:date('2020-01-01')", "map {}", "[1]"] {
            let v = format!("let $x := {value} return ");
            assert_eq!(err(&format!("{v}{call}($x)")), "FORG0006", "{call} {value}");
            assert_eq!(
                err(&format!("{v}if ({call}($x)) then 1 else 2")),
                "FORG0006"
            );
            assert_eq!(err(&format!("{v}(1, 2)[{call}($x)]")), "FORG0006");
            assert_eq!(
                err(&format!("{v}{call}(($x, ())[position() < 9])")),
                "FORG0006"
            );
        }
    }
    // No context item, or one that is not a node.
    assert_eq!(err("not(a)"), "XPDY0002");
    assert_eq!(err("for $x in (1, 2) return $x[not(@id)]"), "XPTY0020");
    // An error in the argument is the argument's.
    assert_eq!(err("for $z in (0, 0) return not(1 idiv $z)"), "FOAR0001");
    assert_eq!(
        err("for $z in (0, 0) return boolean((1 idiv $z, 2))"),
        "FOAR0001"
    );
}

#[test]
fn not_and_boolean_read_their_argument_as_far_as_a_condition_does() {
    // A node first is true whatever follows; `if` never read further,
    // and `not` and `boolean` stop there too instead of computing the
    // whole argument first, as a built-in function otherwise does.
    let q = |cond: &str| format!("for $z in (0, 0) return ({cond})");
    assert_eq!(ok(&q("if ((<a/>, 1 idiv $z)) then 'y' else 'n'")), "y y");
    assert_eq!(ok(&q("not((<a/>, 1 idiv $z))")), "false false");
    assert_eq!(ok(&q("boolean((<a/>, 1 idiv $z))")), "true true");
    assert_eq!(
        ok(&q("if (not((<a/>, 1 idiv $z))) then 'y' else 'n'")),
        "n n"
    );
    assert_eq!(ok(&q("(1, 2)[boolean((<a/>, 1 idiv $z))]")), "1 2 1 2");
    // An error before the first item's truth is known is still raised.
    assert_eq!(err(&q("not((1 idiv $z, <a/>))")), "FOAR0001");
    // A long argument is not held.
    let limited = DynamicContext {
        interrupt: Interrupt::with_memory_limit(None, None, Some(100_000)),
        ..DynamicContext::default()
    };
    let long = "(<a/>, for $i in 1 to 1000000 return string($i))";
    assert_eq!(
        run_with(&format!("if ({long}) then 'y' else 'n'"), &limited).unwrap(),
        "y"
    );
    assert_eq!(
        run_with(&format!("not({long})"), &limited).unwrap(),
        "false"
    );
    assert_eq!(
        run_with(&format!("boolean({long})"), &limited).unwrap(),
        "true"
    );
}
