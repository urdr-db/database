//! Evaluator core (P1-03): variables, FLWOR, conditionals, quantifiers,
//! arithmetic, sequence and node operators, types and casts, `switch`,
//! `typeswitch` and `try`/`catch`.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::{Item, NodeHandle};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn eval_in(q: &str, context: Option<Item>) -> Result<String, DynamicError> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).map_err(DynamicError::from)?;
    let dc = DynamicContext {
        context_item: context,
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc)?;
    Ok(seq
        .iter()
        .map(|i| match i {
            Item::Atomic(a) => urdr_xsd_types::to_string(a),
            Item::Node(n) => format!(
                "<{}>",
                n.name()
                    .map(|n| n.local_name().to_owned())
                    .unwrap_or_default()
            ),
            _ => "?".into(),
        })
        .collect::<Vec<_>>()
        .join(" "))
}

/// The result's items as strings, joined by spaces.
fn eval(q: &str) -> String {
    eval_in(q, None).unwrap_or_else(|e| panic!("{q}: {e}"))
}

/// The error code a query raises.
fn error(q: &str) -> String {
    match eval_in(q, None) {
        Ok(v) => panic!("{q} returned {v}"),
        Err(e) => e.prefixed_code(),
    }
}

fn doc(xml: &str) -> Item {
    let root: NodeHandle = parse_tree(xml.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle();
    Item::Node(root)
}

#[test]
fn flwor_for_let_where_return() {
    assert_eq!(
        eval("for $x in (1, 2, 3) let $y := $x * 10 where $x ne 2 return $y"),
        "10 30"
    );
    assert_eq!(
        eval("for $x at $i in ('a', 'b') return ($i, $x)"),
        "1 a 2 b"
    );
    assert_eq!(
        eval("for $x in (1, 2), $y in ($x, 10) return $x + $y"),
        "2 11 4 12"
    );
    assert_eq!(
        eval("for $x allowing empty at $i in () return ($i, 'e')"),
        "0 e"
    );
    assert_eq!(eval("for $x in (5, 6) count $c return $c"), "1 2");
}

#[test]
fn flwor_variables_shadow() {
    assert_eq!(
        eval("let $x := 1 return (let $x := 2 return $x, $x)"),
        "2 1"
    );
}

#[test]
fn flwor_order_by() {
    assert_eq!(eval("for $x in (3, 1, 2) order by $x return $x"), "1 2 3");
    assert_eq!(
        eval("for $x in (3, 1, 2) order by $x descending return $x"),
        "3 2 1"
    );
    let empty_key = "for $x in (2, 1) let $k := if ($x = 1) then () else $x order by $k";
    assert_eq!(
        eval(&format!("{empty_key} empty greatest return $x")),
        "2 1"
    );
    assert_eq!(eval(&format!("{empty_key} empty least return $x")), "1 2");
    // Stable: equal keys keep their input order.
    assert_eq!(
        eval("for $p at $i in ('b', 'a', 'c') order by $i mod 2 return $p"),
        "a b c"
    );
    assert_eq!(
        error("for $x in (1, 'a') order by $x return $x"),
        "err:XPTY0004"
    );
}

/// A sort reads the order of the first keys from a short hint kept beside
/// each tuple, where the hint settles it. The result is the keys' order.
#[test]
fn order_by_gives_the_order_of_its_keys_whatever_they_are() {
    // Strings that differ within eight bytes, and after them.
    let strings = "for $s in ('abcdefgh2', 'b', 'abcdefgh1', 'a', 'abcdefgh', '') order by $s";
    assert_eq!(
        eval(&format!("{strings} return concat('[', $s, ']')")),
        "[] [a] [abcdefgh] [abcdefgh1] [abcdefgh2] [b]"
    );
    assert_eq!(
        eval(&format!("{strings} descending return concat('[', $s, ']')")),
        "[b] [abcdefgh2] [abcdefgh1] [abcdefgh] [a] []"
    );
    // Code points beyond the first plane come last, as their bytes do.
    assert_eq!(
        eval(
            "let $s := ('\u{e9}', 'e', 'z', 'abcdefgh', 'abcdefg', '\u{10000}', '\u{fffd}', 'e\u{301}')
             return (deep-equal(for $x in $s order by $x return $x, sort($s)),
                     for $x in $s order by $x return string-to-codepoints($x)[1])"
        ),
        "true 97 97 101 101 122 233 65533 65536"
    );
    // 0 and -0 are one key: the next key decides, then the order of the input.
    let zeros = "for $i in 1 to 6
                 let $n := (0e0, -0e0, 1e0, -1e0, 0e0, -0e0)[$i], $s := ('b', 'a', 'x', 'y', 'a', 'b')[$i]";
    assert_eq!(
        eval(&format!("{zeros} order by $n, $s return concat($n, $s)")),
        "-1y -0a 0a 0b -0b 1x"
    );
    assert_eq!(
        eval(&format!(
            "{zeros} order by $n descending, $s return concat($n, $s)"
        )),
        "1x -0a 0a 0b -0b -1y"
    );
    assert_eq!(
        eval(&format!(
            "{zeros} order by $n, $s descending return concat($n, $s)"
        )),
        "-1y 0b -0b -0a 0a 1x"
    );
    // Integers at both ends of 64 bits and beyond them.
    assert_eq!(
        eval(
            "for $x in (3, -9223372036854775808, 18446744073709551616, -1, 9223372036854775807, 0)
             order by $x return $x"
        ),
        "-9223372036854775808 -1 0 3 9223372036854775807 18446744073709551616"
    );
    // Numbers of two kinds, NaN and an empty key.
    assert_eq!(
        eval("for $x in (2, 1.5e0, 1, 2.5e0) order by $x return $x"),
        "1 1.5 2 2.5"
    );
    let nan = "for $x in (1e0, number('NaN'), -1e0, 0e0) let $k := if ($x = 0) then () else $x order by $k";
    assert_eq!(eval(&format!("{nan} return $x")), "0 NaN -1 1");
    assert_eq!(
        eval(&format!("{nan} empty greatest return $x")),
        "-1 1 NaN 0"
    );
    // Keys that cannot be compared still fail.
    assert_eq!(
        error("for $x in ('a', 'b', 1e0, 2e0) order by $x return $x"),
        "err:XPTY0004"
    );
}

#[test]
fn flwor_group_by() {
    assert_eq!(
        eval("for $x in (1, 2, 3, 4, 5) group by $odd := $x mod 2 order by $odd return ($odd, $x)"),
        "0 2 4 1 1 3 5"
    );
    assert_eq!(
        eval("for $w in ('a', 'b', 'a') let $n := 1 group by $w return ($w, $n)"),
        "a 1 1 b 1"
    );
    assert_eq!(
        error("for $x in (1, 2) group by $k := ($x, $x) return $k"),
        "err:XPTY0004"
    );
    // Keys equal across types share a group: numbers by value, a string
    // and an untyped value by text, NaN with NaN and 0 with -0.
    assert_eq!(
        eval(
            "for $x in (1, 1.0, 1e0, xs:float(1), 2, xs:double('NaN'), xs:float('NaN'), \
             0, -0e0, 'a', xs:untypedAtomic('a'), xs:anyURI('a'), 'b') \
             group by $k := $x return count($x)"
        ),
        "4 1 2 2 3 1"
    );
    // Many distinct keys, in order of first appearance.
    assert_eq!(
        eval(
            "let $g := for $i in 1 to 20000 group by $k := $i mod 15000 \
             return count($i) \
             return (count($g), $g[1], $g[5000], $g[15000])"
        ),
        "15000 2 2 1"
    );
}

#[test]
fn conditionals_and_quantifiers() {
    assert_eq!(eval("if (1 = 1) then 'y' else 'n'"), "y");
    assert_eq!(eval("if (()) then 'y' else 'n'"), "n");
    assert_eq!(eval("some $x in (1, 2, 3) satisfies $x gt 2"), "true");
    assert_eq!(eval("every $x in (1, 2, 3) satisfies $x gt 2"), "false");
    assert_eq!(eval("every $x in () satisfies $x"), "true");
    assert_eq!(
        eval("some $x in (1, 2), $y in (2, 3) satisfies $x + $y = 5"),
        "true"
    );
}

#[test]
fn arithmetic() {
    assert_eq!(eval("1 + 2 * 3"), "7");
    assert_eq!(eval("7 idiv 2, 7 mod 2, -7 idiv 2, -7 mod 2"), "3 1 -3 -1");
    assert_eq!(eval("1 div 4"), "0.25");
    assert_eq!(eval("1 div 3"), "0.333333333333333333");
    assert_eq!(eval("1.5 + 1"), "2.5");
    assert_eq!(eval("1e0 div 0"), "INF");
    assert_eq!(eval("-(3)"), "-3");
    assert_eq!(eval("() + 1"), "");
    assert_eq!(error("1 div 0"), "err:FOAR0001");
    assert_eq!(error("1 idiv 0"), "err:FOAR0001");
    assert_eq!(error("'a' + 1"), "err:XPTY0004");
    assert_eq!(error("(1, 2) + 1"), "err:XPTY0004");
    assert_eq!(eval("9223372036854775807 + 1"), "9223372036854775808");
}

#[test]
fn untyped_operands_are_doubles() {
    let d = doc("<a><n>2</n></a>");
    assert_eq!(eval_in("/a/n + 1", Some(d)).unwrap(), "3");
}

#[test]
fn ranges_concat_and_maps() {
    assert_eq!(eval("1 to 4"), "1 2 3 4");
    assert_eq!(eval("3 to 1"), "");
    assert_eq!(
        eval("9223372036854775807 to 9223372036854775808"),
        "9223372036854775807 9223372036854775808"
    );
    assert_eq!(error("1.5 to 2"), "err:XPTY0004");
    assert_eq!(eval("'a' || 1 || () || 'b'"), "a1b");
    assert_eq!(eval("(1, 2) ! (. * 2)"), "2 4");
}

#[test]
fn node_sets_and_comparisons() {
    let d = doc("<r><a/><b/><c/></r>");
    let q = |s: &str| eval_in(s, Some(d.clone())).unwrap();
    assert_eq!(q("/r/c | /r/a"), "<a> <c>");
    assert_eq!(q("/r/* intersect (/r/b, /r/c)"), "<b> <c>");
    assert_eq!(q("/r/* except /r/b"), "<a> <c>");
    assert_eq!(
        q("/r/a << /r/b, /r/a >> /r/b, /r/a is /r/*[1]"),
        "true false true"
    );
    assert_eq!(q("() is /r/a"), "");
    assert_eq!(
        eval_in("(1, /r/a) | /r/b", Some(d))
            .unwrap_err()
            .prefixed_code(),
        "err:XPTY0004"
    );
}

#[test]
fn types_and_casts() {
    assert_eq!(
        eval("1 instance of xs:integer, 1 instance of xs:string"),
        "true false"
    );
    assert_eq!(
        eval("(1, 2) instance of xs:integer+, () instance of xs:integer?"),
        "true true"
    );
    assert_eq!(eval("(1, 2) treat as xs:integer*"), "1 2");
    assert_eq!(error("'a' treat as xs:integer"), "err:XPDY0050");
    assert_eq!(eval("'12' cast as xs:integer + 1"), "13");
    assert_eq!(eval("() cast as xs:integer?"), "");
    assert_eq!(error("() cast as xs:integer"), "err:XPTY0004");
    assert_eq!(error("'x' cast as xs:integer"), "err:FORG0001");
    assert_eq!(
        eval("'x' castable as xs:integer, '1' castable as xs:integer"),
        "false true"
    );
}

#[test]
fn switch_and_typeswitch() {
    assert_eq!(
        eval("switch (2) case 1 return 'a' case 2 case 3 return 'b' default return 'c'"),
        "b"
    );
    assert_eq!(
        eval("switch (()) case () return 'empty' default return 'c'"),
        "empty"
    );
    assert_eq!(
        eval("switch ('x') case 1 return 'a' default return 'c'"),
        "c"
    );
    assert_eq!(
        eval(
            "typeswitch (1.5) case $i as xs:integer return $i case $d as xs:decimal return $d + 1 default return 0"
        ),
        "2.5"
    );
    assert_eq!(
        eval("typeswitch ('s') case xs:integer | xs:string return 'is' default $v return $v"),
        "is"
    );
}

#[test]
fn try_catch() {
    assert_eq!(eval("try { 1 div 0 } catch * { 'caught' }"), "caught");
    assert_eq!(
        eval("try { 1 div 0 } catch err:FOAR0001 { $err:code }"),
        "err:FOAR0001"
    );
    assert_eq!(
        eval("try { 1 div 0 } catch err:XPTY0004 { 1 } catch * { 2 }"),
        "2"
    );
    assert_eq!(
        error("try { 1 div 0 } catch err:XPTY0004 { 1 }"),
        "err:FOAR0001"
    );
    assert_eq!(eval("try { 1 } catch * { 2 }"), "1");
}

/// Says every expression that starts in the first 40 bytes is in `q.xq`,
/// on the line of its first byte's offset and the column of its length.
#[derive(Debug)]
struct ByOffset;

impl urdr_xq_exec::ErrorPlaces for ByOffset {
    fn place(&self, span: urdr_xq_exec::Span) -> Option<urdr_xq_exec::ErrorPlace> {
        (span.start > 0 && span.start < 40).then(|| urdr_xq_exec::ErrorPlace {
            module: "q.xq".into(),
            line: span.start,
            column: span.end - span.start,
        })
    }
}

#[test]
fn catch_learns_the_place_of_an_error_from_the_host() {
    let run = |q: &str, places: bool| {
        let sc = StaticContext::new(Language::XQuery, Version::V3_1);
        let module = analyze_query(q, &sc, &NoModules).unwrap();
        let plan = lower(&module).unwrap();
        let dc = DynamicContext {
            error_places: places.then(|| {
                std::sync::Arc::new(ByOffset) as std::sync::Arc<dyn urdr_xq_exec::ErrorPlaces>
            }),
            ..DynamicContext::default()
        };
        evaluate_to_sequence(&plan, &dc)
            .unwrap()
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => urdr_xsd_types::to_string(a),
                _ => "?".into(),
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let q = "try { (1, 1 div 0) } catch * { $err:module, $err:line-number, $err:column-number, \
             $err:line-number instance of xs:integer }";
    // `1 div 0` starts at byte 10 and is 7 bytes long.
    assert_eq!(run(q, true), "q.xq 10 7 true");
    // Without a host that knows, and where the host knows no place, the
    // three are empty.
    assert_eq!(run(q, false), "false");
    assert_eq!(
        run(
            "try { 1 div 0 } catch * { count(($err:module, $err:line-number)) }",
            true
        ),
        "2"
    );
    assert_eq!(
        run(
            "declare function local:f() { error() }; \
             try { local:f() } catch * { $err:line-number }",
            true
        ),
        "29"
    );
    // An error that has left a pragma's scope is still the main module's.
    assert_eq!(
        run(
            "try { (# urdr:static-base-uri u:x #) { 1 div 0 } } \
             catch * { $err:line-number }",
            true
        ),
        "39"
    );
    // An error of an expression evaluated from a string is one of the
    // call: the 3 would be its place in that string.
    assert_eq!(
        run(
            "try { Q{urn:urdr:xpath}evaluate('   1 div 0', map {}) } catch * { $err:line-number }",
            true
        ),
        "6"
    );
    // An error raised again where the host knows no place (here, past
    // byte 40) is still an error of the place it came from.
    assert_eq!(
        run(
            "try { try { 1 div 0 } catch * {            error($err:code, 'again') } } \
             catch * { $err:line-number, $err:description }",
            true
        ),
        "12 again"
    );
}

#[test]
fn missing_features_are_never_caught() {
    // A feature that is not implemented must not look like a caught error.
    assert_eq!(
        error("try { transform(map {}) } catch * { 'caught' }"),
        "urdr:NIMP0001"
    );
}

#[test]
fn global_variables_may_refer_forwards() {
    assert_eq!(
        eval("declare variable $x := $y + 3; declare variable $y := 17; $x + 5"),
        "25"
    );
}

#[test]
fn builtin_functions() {
    assert_eq!(
        eval("count((1, 2, 3)), empty(()), exists(1)"),
        "3 true true"
    );
    assert_eq!(
        eval("sum((1, 2.5)), avg((1, 2, 3, 4)), max((1, 3e0, 2))"),
        "3.5 2.5 3"
    );
    assert_eq!(eval("sum(()), min(('b', 'a'))"), "0 a");
    assert_eq!(eval("subsequence(1 to 10, 2.5, 2)"), "3 4");
    assert_eq!(eval("distinct-values((1, 1.0, 'a', 'a', 2))"), "1 a 2");
    assert_eq!(eval("index-of((10, 20, 10), 10)"), "1 3");
    assert_eq!(
        eval("insert-before((1, 2), 2, 9), remove((1, 2, 3), 2)"),
        "1 9 2 1 3"
    );
    assert_eq!(
        eval("concat('a', 1, ()), string-join(('x', 'y'), '-'), substring('motor car', 6)"),
        "a1 x-y  car"
    );
    assert_eq!(
        eval("normalize-space('  a  b '), translate('abc', 'ab', 'B')"),
        "a b Bc"
    );
    assert_eq!(eval("'Ab' => upper-case(), string-length('dvě')"), "AB 3");
    assert_eq!(
        eval("tokenize('a,b,,c', ','), replace('abc', 'b', 'X')"),
        "a b  c aXc"
    );
    assert_eq!(
        eval("matches('abc', '^A', 'i'), compare('a', 'b')"),
        "true -1"
    );
    assert_eq!(
        eval("round(2.5), round(-2.5), round-half-to-even(2.5)"),
        "3 -2 2"
    );
    // Doubles round by their exact binary value.
    assert_eq!(
        eval(
            "round(0.15e0, 1), round-half-to-even(150.015e0, 2), round-half-to-even(250.025e0, 2)"
        ),
        "0.1 150.01 250.03"
    );
    assert_eq!(
        eval("round(3.14159, 2), floor(-1.5), abs(-3), ceiling(1.2)"),
        "3.14 -2 3 2"
    );
    assert_eq!(eval("number('x'), number('12')"), "NaN 12");
    assert_eq!(
        eval("xs:integer('42') + 1, xs:date('2024-01-02')"),
        "43 2024-01-02"
    );
    let d = doc("<r><a x='1'><b/><!-- c --></a><a x='1'><b/></a><a x='2'/></r>");
    assert_eq!(
        eval_in(
            "deep-equal(/r/a[1], /r/a[2]), deep-equal(/r/a[1], /r/a[3])",
            Some(d)
        )
        .unwrap(),
        "true false"
    );
    assert_eq!(
        eval("deep-equal((1, 'a'), (1.0, 'a')), not(()), boolean('x')"),
        "true true true"
    );
    assert_eq!(error("exactly-one((1, 2))"), "err:FORG0005");
    assert_eq!(error("codepoints-to-string(0)"), "err:FOCH0001");
    assert_eq!(
        error("contains('a', 'b', 'http://example.com/coll')"),
        "err:FOCH0002"
    );
}

#[test]
fn focus_functions() {
    assert_eq!(eval("(5, 6, 7)[position() = last()]"), "7");
    assert_eq!(eval("(5, 6, 7)[last() - 1]"), "6");
    assert_eq!(eval("(5, 6, 7) ! (position() * 10)"), "10 20 30");
    let d = doc("<r><a>x</a><a>y</a><b>z</b></r>");
    assert_eq!(
        eval_in("/r/*[last()]/name(), /r/a/string(), count(/r/a)", Some(d)).unwrap(),
        "b x y 2"
    );
    assert_eq!(error("position()"), "err:XPDY0002");
}

#[test]
fn huge_sequences_stream_or_hit_the_memory_limit() {
    // These read only part of a sequence of three billion integers.
    assert_eq!(eval("count(subsequence(1 to 3000000000, 5, 3))"), "3");
    assert_eq!(
        eval("head(1 to 3000000000), exists(1 to 3000000000)"),
        "1 true"
    );
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let q = "let $x := 1 to 3000000000 return count($x)";
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap();
    let dc = DynamicContext {
        interrupt: urdr_xq_exec::Interrupt::with_memory_limit(None, None, Some(1 << 20)),
        ..DynamicContext::default()
    };
    let e = evaluate_to_sequence(&plan, &dc).unwrap_err();
    assert_eq!(e.prefixed_code(), "urdr:LIMT0001");
}

#[test]
fn declared_functions() {
    assert_eq!(
        eval(
            "declare function local:fact($n as xs:integer) as xs:integer {
               if ($n le 1) then 1 else $n * local:fact($n - 1)
             };
             local:fact(20)"
        ),
        "2432902008176640000"
    );
    // Arguments follow the function conversion rules.
    assert_eq!(
        eval(
            "declare function local:d($x as xs:double) { $x * 2 }; local:d(1) instance of xs:double"
        ),
        "true"
    );
    assert_eq!(
        error("declare function local:s($x as xs:string) { $x }; local:s(1)"),
        "err:XPTY0004"
    );
    assert_eq!(
        eval(
            "declare function local:a() { local:b() }; declare function local:b() { 7 }; local:a()"
        ),
        "7"
    );
}

#[test]
fn function_items() {
    assert_eq!(
        eval("let $add := function($a, $b) { $a + $b } return $add(2, 3)"),
        "5"
    );
    assert_eq!(
        eval("let $n := 10 let $f := function($x) { $x + $n } return $f(1)"),
        "11"
    );
    assert_eq!(eval("count#1((1, 2, 3)), (1, 2) => sum()"), "3 3");
    assert_eq!(eval("for-each(1 to 3, function($x) { $x * $x })"), "1 4 9");
    assert_eq!(
        eval("filter(1 to 6, function($x) { $x mod 2 = 0 })"),
        "2 4 6"
    );
    assert_eq!(
        eval("fold-left(1 to 4, 0, function($a, $b) { $a + $b })"),
        "10"
    );
    assert_eq!(
        eval("fold-right(1 to 3, (), function($a, $b) { ($b, $a) })"),
        "3 2 1"
    );
    assert_eq!(
        eval("sort((3, 1, 2)), sort((1, -3, 2), (), abs#1)"),
        "1 2 3 1 2 -3"
    );
    assert_eq!(
        eval(
            "declare function local:sq($x) { $x * $x }; function-lookup(QName('http://www.w3.org/2005/xquery-local-functions', 'local:sq'), 1)(4)"
        ),
        "16"
    );
    assert_eq!(
        eval("function-arity(substring#2), (upper-case#1)('a')"),
        "2 A"
    );
    assert_eq!(
        error("let $f := function($x) { $x } return $f(1, 2)"),
        "err:XPTY0004"
    );
    // Keys that cannot all be compared are an error, not a crash.
    assert_eq!(
        error("sort((1, 'a', 2, 'b', 3, xs:date('2020-01-01')))"),
        "err:XPTY0004"
    );
    assert_eq!(
        error("for $x in (1, 'a', 2) order by $x return $x"),
        "err:XPTY0004"
    );
}

#[test]
fn deep_recursion_stops_cleanly() {
    let f = "declare function local:f($n) { if ($n = 0) then 0 else 1 + local:f($n - 1) };";
    // Query threads have 16 MB of stack (urdr-server); the default depth
    // limit stops runaway recursion well before that runs out, even in a
    // debug build.
    let run = move |q: String| {
        std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(move || eval_in(&q, None).map_err(|e| e.prefixed_code()))
            .unwrap()
            .join()
            .unwrap()
    };
    assert_eq!(
        run(format!("{f} local:f(100000)")),
        Err("urdr:LIMT0002".into())
    );
    assert_eq!(run(format!("{f} local:f(150)")), Ok("150".into()));
}

#[test]
fn maps_and_arrays() {
    assert_eq!(eval("map { 'a': 1, 'b': (2, 3) }?b"), "2 3");
    assert_eq!(
        eval("let $m := map { 1: 'x' } return ($m(1), $m?1, map:size($m))"),
        "x x 1"
    );
    assert_eq!(
        eval("[1, (2, 3), ()]?2, array { 1 to 3 }?*, array:size([(), ()])"),
        "2 3 1 2 3 2"
    );
    assert_eq!(eval("([10, 20], [30])?1"), "10 30");
    assert_eq!(
        eval("map:keys(map:merge((map { 'a': 1 }, map { 'b': 2 })))"),
        "a b"
    );
    assert_eq!(
        eval("map:merge((map { 'a': 1 }, map { 'a': 2 }), map { 'duplicates': 'combine' })?a"),
        "1 2"
    );
    assert_eq!(
        eval("map:get(map:put(map:entry('k', 1), 'k', 2), 'k'), map:contains(map {}, 1)"),
        "2 false"
    );
    assert_eq!(
        eval("array:append([1], 2)?*, array:reverse([1, 2])?*, array:flatten([1, [2, [3]]])"),
        "1 2 2 1 1 2 3"
    );
    assert_eq!(
        eval("array:subarray([1, 2, 3, 4], 2, 2)?*, array:head([5, 6]), array:tail([5, 6])?*"),
        "2 3 5 6"
    );
    assert_eq!(
        eval("array:for-each([1, 2], function($x) { $x * 10 })?*"),
        "10 20"
    );
    assert_eq!(
        eval("array:fold-left([1, 2, 3], 0, function($a, $b) { $a + $b })"),
        "6"
    );
    assert_eq!(
        eval(
            "array:sort([3, 1, 2])?*, map:for-each(map { 'a': 1 }, function($k, $v) { $k || $v })"
        ),
        "1 2 3 a1"
    );
    assert_eq!(
        eval("map:find(([map { 'x': 1 }], map { 'y': map { 'x': 2 } }), 'x')?*"),
        "1 2"
    );
    assert_eq!(error("[1, 2](3)"), "err:FOAY0001");
    assert_eq!(error("map { 'a': 1, 'a': 2 }"), "err:XQDY0137");
    assert_eq!(error("(1)?a"), "err:XPTY0004");
}

#[test]
fn raised_errors() {
    assert_eq!(error("error()"), "err:FOER0000");
    assert_eq!(error("error(xs:QName('err:XPTY0004'))"), "err:XPTY0004");
    assert_eq!(
        error("error(QName('http://example.org/e', 'e:oops'), 'bad')"),
        "Q{http://example.org/e}oops"
    );
    assert_eq!(
        eval(
            "declare namespace e = 'http://example.org/e'; \
             try { error(xs:QName('e:oops'), 'bad', (1, 2)) } \
             catch e:oops { local-name-from-QName($err:code), $err:description, $err:value }"
        ),
        "oops bad 1 2"
    );
    assert_eq!(
        eval("try { error((), 'd') } catch err:FOER0000 { 'caught' }"),
        "caught"
    );
    assert_eq!(
        eval("try { error(xs:QName('err:FORG0001')) } catch err:XPTY0004 { 1 } catch * { 2 }"),
        "2"
    );
}

#[test]
fn window_clauses() {
    // Tumbling windows of three.
    assert_eq!(
        eval(
            "for tumbling window $w in (1 to 7) \
             start at $s when true() end at $e when $e - $s eq 2 \
             return sum($w)"
        ),
        "6 15 7"
    );
    // `only end` drops the last, unfinished window.
    assert_eq!(
        eval(
            "for tumbling window $w in (1 to 7) \
             start at $s when true() only end at $e when $e - $s eq 2 \
             return sum($w)"
        ),
        "6 15"
    );
    // Without an end, a window ends before the next start.
    assert_eq!(
        eval(
            "for tumbling window $w in (2, 4, 6, 8, 10, 12, 14) \
             start $x when $x mod 3 eq 0 \
             return string-join($w ! string(), '-')"
        ),
        "6-8-10 12-14"
    );
    // Sliding windows overlap; previous and next see the neighbours.
    assert_eq!(
        eval(
            "for sliding window $w in (1 to 4) \
             start $x at $s previous $p when true() \
             end at $e next $n when $e - $s eq 1 \
             return count($p) * 10 + count($w)"
        ),
        "2 12 12 11"
    );
    assert_eq!(
        eval(
            "for sliding window $w in ('a', 'b', 'c') \
             start $x when true() only end $y when $y ne $x \
             return string-join($w)"
        ),
        "ab bc"
    );
}

#[test]
fn partial_application() {
    assert_eq!(eval("let $f := substring(?, 2) return $f('abc')"), "bc");
    assert_eq!(
        eval("let $f := substring('abcd', ?, ?) return $f(2, 2)"),
        "bc"
    );
    assert_eq!(eval("function-arity(concat('a', ?, ?))"), "2");
    assert_eq!(
        eval("let $add := function($a, $b) { $a + $b } return $add(?, 10)(5)"),
        "15"
    );
    assert_eq!(eval("('abc' => substring(?))(2)"), "bc");
    assert_eq!(eval("for-each((1, 2), math:pow(?, 2))"), "1 4");
    assert_eq!(eval("map { 'a': 1 }(?)('a')"), "1");
    assert_eq!(error("let $f := substring#2 return $f(?)"), "err:XPTY0004");
    assert_eq!(
        eval("declare function local:f($a, $b) { $a || $b }; local:f(?, 'x')('y')"),
        "yx"
    );
}

#[test]
fn format_number() {
    assert_eq!(eval("format-number(1234.5, '#,##0.00')"), "1,234.50");
    assert_eq!(eval("format-number(0.125, '0.0%')"), "12.5%");
    assert_eq!(eval("format-number((), '0')"), "NaN");
    assert_eq!(
        eval(
            "declare default decimal-format decimal-separator = ',' grouping-separator = '.'; \
             format-number(1234.5, '#.##0,00')"
        ),
        "1.234,50"
    );
    assert_eq!(
        eval(
            "declare namespace d = 'urn:d'; \
             declare decimal-format d:f minus-sign = '~' NaN = 'none'; \
             (format-number(-1, '0', 'd:f'), format-number(xs:double('NaN'), '0', 'd:f'))"
        ),
        "~1 none"
    );
    assert_eq!(error("format-number(1, '0', 'nope')"), "err:FODF1280");
    assert_eq!(error("format-number(1, '0.0.0')"), "err:FODF1310");
}

#[test]
fn parse_json() {
    assert_eq!(
        eval(
            r#"let $m := parse-json('{"a": [1, true, null, "x"]}') return ($m?a?1, $m?a?2, $m?a?4)"#
        ),
        "1 true x"
    );
    assert_eq!(eval("parse-json('[]') instance of array(*)"), "true");
    assert_eq!(eval("parse-json(())"), "");
    // Option values are atomized.
    assert_eq!(
        eval(r#"parse-json('{"a": 1, "a": 2}', map { 'duplicates': <d>use-last</d> })?a"#),
        "2"
    );
    // The fallback function replaces characters XML cannot hold.
    assert_eq!(
        eval(r#"parse-json('"a\u0000b"', map { 'fallback': function($e) { '[' || $e || ']' } })"#),
        "a[\\u0000]b"
    );
    assert_eq!(eval(r#"parse-json('"a\u0000b"')"#), "a\u{FFFD}b");
    assert_eq!(error("parse-json('[1,]')"), "err:FOJS0001");
    assert_eq!(
        error(r#"parse-json('{"a": 1, "a": 2}', map { 'duplicates': 'reject' })"#),
        "err:FOJS0003"
    );
    assert_eq!(
        error("parse-json('1', map { 'escape': true(), 'fallback': function($e) { $e } })"),
        "err:FOJS0005"
    );
    assert_eq!(
        error("parse-json('\"\\u0000\"', map { 'fallback': function($e) { error() } })"),
        "err:FOER0000"
    );
}

#[test]
fn focus_and_constructor_function_items() {
    assert_eq!(eval("xs:int#1('12') + 1"), "13");
    assert_eq!(eval("xs:date#1(()) => empty()"), "true");
    assert_eq!(eval("function-name(xs:double#1)"), "xs:double");
    assert_eq!(eval("function-lookup(xs:QName('xs:integer'), 1)('7')"), "7");
    assert_eq!(error("xs:integer#1('x')"), "err:FORG0001");
    // A focus function keeps the focus where its item is made.
    assert_eq!(eval("(<a/>, <b/>) ! (let $f := name#0 return $f())"), "a b");
    assert_eq!(eval("(1 to 3)[position#0() = last#0()]"), "3");
    assert_eq!(
        eval("(<a/>, <b/>)[function-lookup(xs:QName('fn:last'), 0)() = 2] ! name()"),
        "a b"
    );
    assert_eq!(error("let $f := name#0 return $f()"), "err:XPDY0002");
}

#[test]
fn kind_tests_with_types_and_document_tests() {
    assert_eq!(
        eval(
            "let $e := <a x='1'>t</a> return ($e instance of element(*, xs:untyped), \
             $e instance of element(a, xs:anyType), $e instance of element(*, xs:string), \
             $e/@x instance of attribute(x, xs:untypedAtomic), \
             $e/@x instance of attribute(*, xs:anySimpleType), \
             $e/@x instance of attribute(*, xs:integer))"
        ),
        // Under construction mode preserve, the default, a constructed
        // element is xs:anyType; under strip it is xs:untyped.
        "false true false true true false"
    );
    assert_eq!(
        eval(
            "declare construction strip; <a/> instance of element(*, xs:untyped), \
             <a/> instance of element(a, xs:anyType)"
        ),
        "true true"
    );
    assert_eq!(
        eval(
            "let $d := document { <!--c-->, <a/>, <?p?> } return \
             ($d instance of document-node(element(a)), $d instance of document-node(element(b)), \
             document { <a/>, <b/> } instance of document-node(element(*)), \
             document { 'text', <a/> } instance of document-node(element(*)))"
        ),
        "true false false false"
    );
}

#[test]
fn string_constructors() {
    assert_eq!(
        eval(r#"let $n := (1, 2) return ``[a `{$n}` b `{}` `{<x>y</x>}`!]``"#),
        "a 1 2 b  y!"
    );
    assert_eq!(error("``[`{map {}}`]``"), "err:FOTY0013");
}

#[test]
fn xs_numeric() {
    assert_eq!(
        eval(
            "(3 instance of xs:numeric, 'a' instance of xs:numeric, \
             xs:numeric('12') instance of xs:double, 17 cast as xs:numeric instance of xs:integer, \
             '1.5.1' castable as xs:numeric, \
             (function($n as xs:numeric) { $n + 1 })(<a>2</a>) instance of xs:double)"
        ),
        "true false true true false true"
    );
}

#[test]
fn list_types() {
    assert_eq!(eval("xs:NMTOKENS(' a  b\tc ')"), "a b c");
    assert_eq!(eval("count(' x y ' cast as xs:IDREFS)"), "2");
    assert_eq!(eval("xs:ENTITIES(())"), "");
    assert_eq!(eval("'a b' castable as xs:NMTOKENS"), "true");
    assert_eq!(eval("'  ' castable as xs:NMTOKENS"), "false");
    assert_eq!(eval("1 castable as xs:NMTOKENS"), "false");
    assert_eq!(error("'  ' cast as xs:NMTOKENS"), "err:FORG0001");
    assert_eq!(error("'a :b' cast as xs:IDREFS"), "err:FORG0001");
    assert_eq!(error("1 cast as xs:NMTOKENS"), "err:XPTY0004");
    assert_eq!(eval("xs:IDREFS#1('p q')"), "p q");
    assert_eq!(eval("function-name(xs:NMTOKENS#1)"), "xs:NMTOKENS");
    assert_eq!(
        eval("function-lookup(xs:QName('xs:ENTITIES'), 1)('e f') instance of xs:ENTITY+"),
        "true"
    );
}

#[test]
fn untyped_values_are_not_qnames() {
    assert_eq!(
        error(
            "declare function local:f($q as xs:QName) { $q }; \
             local:f(xs:untypedAtomic('xs:integer'))"
        ),
        "err:XPTY0117"
    );
    assert_eq!(
        error("local-name-from-QName(xs:untypedAtomic('a'))"),
        "err:XPTY0117"
    );
}

#[test]
fn aggregates_need_ordered_and_summable_types() {
    assert_eq!(error("max(xs:duration('P1D'))"), "err:FORG0006");
    assert_eq!(error("min(QName('urn:x', 'a'))"), "err:FORG0006");
    assert_eq!(error("sum(xs:duration('P1D'))"), "err:FORG0006");
    assert_eq!(eval("sum(xs:dayTimeDuration('P1D'))"), "P1D");
    assert_eq!(
        eval("max((xs:anyURI('http://a'), xs:anyURI('http://b'))) instance of xs:anyURI"),
        "true"
    );
    assert_eq!(
        eval("max((xs:anyURI('http://a'), 'http://b')) instance of xs:string"),
        "true"
    );
}

#[test]
fn function_types() {
    assert_eq!(
        eval(
            "declare function local:f($x as xs:long, $y as xs:NCName) as element(e) { <e/> }; \
             (local:f#2 instance of function(xs:long, xs:NCName) as element(e), \
             local:f#2 instance of function(xs:anyAtomicType?, xs:anyAtomicType?) as element(e), \
             local:f#2 instance of function(xs:int, xs:NCName) as node())"
        ),
        "true false true"
    );
    // Built-in functions have the types Functions and Operators gives them.
    assert_eq!(
        eval(
            "(floor#1 instance of function(xs:integer) as xs:numeric?, \
             floor#1 instance of function(xs:numeric) as xs:numeric, \
             name#1 instance of function(node()?) as xs:string, \
             concat(?, 'x') instance of function(xs:string) as xs:string)"
        ),
        "true false true true"
    );
    // Maps and arrays are functions of their keys and positions.
    assert_eq!(
        eval(
            "(map { 1: 'a' } instance of function(xs:integer) as xs:string?, \
             map { 1: 'a' } instance of function(xs:integer) as xs:string, \
             ['a'] instance of function(xs:integer) as xs:string, \
             ['a'] instance of function(xs:string) as xs:string)"
        ),
        "true false true false"
    );
}

#[test]
fn function_coercion() {
    // The coerced function converts its argument to xs:double, which the
    // inner function, expecting xs:float, does not accept.
    assert_eq!(
        error(
            "declare function local:g($f as function(xs:double) as xs:double) { $f(1.5) }; \
             local:g(function($x as xs:float) { $x })"
        ),
        "err:XPTY0004"
    );
    assert_eq!(
        eval(
            "declare function local:g($f as function(xs:double) as xs:double) { $f(1) }; \
             local:g(function($x) { $x + 1 }) instance of xs:double"
        ),
        "true"
    );
    assert_eq!(
        eval("filter(1 to 4, function($i) { <a>{$i mod 2}</a> })"),
        "1 3"
    );
}

#[test]
fn xs_error_has_no_values() {
    assert_eq!(eval("xs:error(())"), "");
    assert_eq!(eval("() cast as xs:error?"), "");
    assert_eq!(
        eval("(() castable as xs:error?, 1 castable as xs:error)"),
        "true false"
    );
    assert_eq!(error("1 cast as xs:error"), "err:FORG0001");
    assert_eq!(error("() cast as xs:error"), "err:XPTY0004");
    assert_eq!(error("xs:error(1)"), "err:FORG0001");
    assert_eq!(error("1 treat as xs:error"), "err:XPDY0050");
    assert_eq!(
        eval(
            "(xs:error#1 instance of function(xs:anyAtomicType?) as empty-sequence(), \
             function() as empty-sequence() { () } instance of function() as xs:error?)"
        ),
        "true true"
    );
    // Errors in evaluating the operand of `castable as` are raised.
    assert_eq!(error("error() castable as xs:integer"), "err:FOER0000");
    assert_eq!(eval("(1 to 3) castable as xs:integer"), "false");
    // So are errors in atomizing it: a map or function item has no
    // typed value.
    assert_eq!(error("map {} castable as xs:integer"), "err:FOTY0013");
    assert_eq!(error("true#0 castable as xs:boolean?"), "err:FOTY0013");
    assert_eq!(error("number(true#0)"), "err:FOTY0013");
    assert_eq!(eval("number('x') != number('x')"), "true");
}

#[test]
fn descendant_steps_keep_positional_predicates() {
    // `//*[last() <= 1]` asks each element's parent, not all descendants.
    assert_eq!(eval("count(document { <A><B/></A> }//*[last() <= 1])"), "2");
    assert_eq!(
        eval("count(document { <A><B/><B/></A> }//B[position() = 1])"),
        "1"
    );
}

#[test]
fn group_by_keys_and_types() {
    // Both keys name the last binding of $y.
    assert_eq!(
        eval("count(for $y in 1 to 10 group by $y := $y, $y := $y mod 2 return $y)"),
        "2"
    );
    // A declared type applies to the atomized key.
    assert_eq!(
        eval("for $a in <a x='1'/>/@x group by $k as xs:untypedAtomic := $a return string($k)"),
        "1"
    );
    assert_eq!(
        error("for $a in <a x='1'/>/@x group by $k as attribute() := $a return 1"),
        "err:XPTY0004"
    );
}

#[test]
fn allowing_empty_checks_declared_type() {
    assert_eq!(
        eval("for $x as xs:integer? allowing empty in () return count($x)"),
        "0"
    );
    assert_eq!(
        error("for $x as xs:integer allowing empty in () return 1"),
        "err:XPTY0004"
    );
}

#[test]
fn default_language_from_host() {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query("default-language()", &ctx, &NoModules).unwrap()).unwrap();
    let dc = DynamicContext {
        default_language: Some("fr-CA".into()),
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc).unwrap();
    match seq.iter().next() {
        Some(Item::Atomic(a)) => assert_eq!(urdr_xsd_types::to_string(a), "fr-CA"),
        other => panic!("returned {other:?}"),
    }
    assert_eq!(eval("default-language()"), "en");
}

/// Runs `q` with XML 1.1 turned on in both contexts.
fn eval_xml11(q: &str) -> Result<String, String> {
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.xml11 = true;
    let program = analyze_query(q, &ctx, &NoModules).map_err(|e| e.code().to_owned())?;
    let plan = lower(&program).map_err(|e| e.to_string())?;
    let dc = DynamicContext {
        xml11: true,
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc).map_err(|e| e.prefixed_code())?;
    Ok(seq
        .iter()
        .map(|i| match i {
            Item::Atomic(a) => urdr_xsd_types::to_string(a),
            _ => "?".into(),
        })
        .collect::<Vec<_>>()
        .join(" "))
}

#[test]
fn xml11_characters_and_undeclarations() {
    // C0 controls: from codepoints and from character references.
    assert_eq!(error("codepoints-to-string(8)"), "err:FOCH0001");
    assert_eq!(
        eval_xml11("string-to-codepoints(codepoints-to-string(8))").unwrap(),
        "8"
    );
    assert_eq!(eval_xml11("string-to-codepoints('&#x7;')").unwrap(), "7");
    // NEL and LS end lines in XML 1.1 query text.
    assert_eq!(
        eval_xml11("string-to-codepoints('a\r\u{85}b\u{2028}c')").unwrap(),
        "97 10 98 10 99"
    );
    assert_eq!(eval("string-to-codepoints('a\u{85}b')"), "97 133 98");
    // Namespace undeclarations in direct constructors.
    let q = r#"let $a := <a xmlns:foo="http://www.w3.org/"><b xmlns:foo=""/></a>
               return (in-scope-prefixes($a) = 'foo', in-scope-prefixes($a/b) = 'foo')"#;
    assert_eq!(eval_xml11(q).unwrap(), "true false");
    let undeclared = r#"<a xmlns:foo="u"><b xmlns:foo="" foo:c=""/></a>"#;
    assert_eq!(eval_xml11(undeclared).unwrap_err(), "XPST0081");
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let err = analyze_query(
        r#"<a xmlns:foo="u"><b xmlns:foo=""/></a>"#,
        &ctx,
        &NoModules,
    )
    .err()
    .map(|e| e.code().to_owned());
    assert_eq!(err.as_deref(), Some("XQST0085"));
}

#[test]
fn xml11_parse_xml() {
    let q = r#"in-scope-prefixes(parse-xml('<?xml version="1.1"?><a xmlns:p="u"><b xmlns:p=""/></a>')/a/b)"#;
    assert_eq!(eval_xml11(q).unwrap(), "xml");
    assert_eq!(
        error(r#"parse-xml('<?xml version="1.1"?><a xmlns:p="u"><b xmlns:p=""/></a>')"#),
        "err:FODC0006"
    );
}
