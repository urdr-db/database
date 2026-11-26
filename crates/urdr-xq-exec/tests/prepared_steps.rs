//! A function body run from its prepared steps (performance review of
//! 25 Nov 2026, finding Q4, stage 6) gives what the evaluator gave
//! before for it: the same value, or the same error with the same
//! message, at the same place and marked with the same module, and the
//! same refusal at the memory limit and at the limit on nested calls.
//!
//! Every query here runs both ways, the second time with
//! [`DynamicContext::old_evaluation`], and the two outcomes are
//! compared whole. The tests that name an answer say what it is; the
//! others say only that the two ways agree, over every kind of step in
//! every place a value can go.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use urdr_xdm::{AtomicValue, Item, Sequence};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{ModuleResolver, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, DynamicError, Interrupt, TraceSink, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, ModulePlace, Op, OpKind, UserFunction, lower_with};
use urdr_xq_syntax::{Language, Version};

/// Library modules by namespace.
struct Libraries(&'static [(&'static str, &'static str)]);

impl ModuleResolver for Libraries {
    fn resolve(&self, namespace: &str, _locations: &[String]) -> Vec<String> {
        self.0
            .iter()
            .filter(|(ns, _)| *ns == namespace)
            .map(|(_, src)| (*src).to_owned())
            .collect()
    }
}

const NO_LIBRARIES: Libraries = Libraries(&[]);

fn plan(q: &str, libraries: &Libraries) -> Op {
    plan_with(q, libraries, None)
}

/// The plan of `q`; with `rising`, maps that have that key rise out of
/// the content of an element, as an XSLT host has them.
fn plan_with(q: &str, libraries: &Libraries, rising: Option<&str>) -> Op {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let program = analyze_program(q, &ctx, libraries).unwrap_or_else(|e| panic!("{q}: {e:?}"));
    // Every library has a place, so an error says which module's code it
    // left.
    let places: Vec<Option<ModulePlace>> = program
        .sources
        .iter()
        .map(|source| {
            let (namespace, _) = libraries.0.iter().find(|(_, src)| *src == source.text)?;
            Some(ModulePlace {
                name: (*namespace).into(),
                base_uri: format!("urdr:/{namespace}").into(),
                text: source.text.as_str().into(),
            })
        })
        .collect();
    lower_with(
        &program.main,
        &LowerOptions {
            libraries: &program.libraries,
            places: &places,
            schemas: &program.schemas,
            rising_maps: rising,
            ..LowerOptions::default()
        },
    )
    .unwrap_or_else(|e| panic!("{q}: {e:?}"))
}

/// What a run gives: the value, serialized so that the kinds of its
/// items show, or the error whole.
type Outcome = Result<String, DynamicError>;

fn evaluate(plan: &Op, dc: &DynamicContext) -> Outcome {
    let seq = evaluate_to_sequence(plan, dc)?;
    let params = Params {
        omit_xml_declaration: true,
        ..Params::for_method(Method::Adaptive)
    };
    Ok(serialize(&seq, &params).unwrap())
}

/// The outcome of `q` run from prepared steps, which must be the
/// outcome of the old way under the same context.
fn both_with(q: &str, libraries: &Libraries, dc: impl Fn() -> DynamicContext) -> Outcome {
    both_ways(&plan(q, libraries), q, dc)
}

fn both_ways(plan: &Op, q: &str, dc: impl Fn() -> DynamicContext) -> Outcome {
    let new = evaluate(plan, &dc());
    let old = evaluate(
        plan,
        &DynamicContext {
            old_evaluation: true,
            ..dc()
        },
    );
    assert_eq!(new, old, "the two ways differ for\n{q}");
    new
}

fn both(q: &str) -> Outcome {
    both_with(q, &NO_LIBRARIES, DynamicContext::default)
}

fn value(q: &str) -> String {
    both(q).unwrap_or_else(|e| panic!("{q}: {e:?}"))
}

fn error(q: &str) -> String {
    match both(q) {
        Ok(v) => panic!("{q}: no error, but {v}"),
        Err(e) => e.prefixed_code(),
    }
}

/// A function whose body is `{B}`, with parameters of no item, one
/// number, three numbers, a string, an element and two elements, and the
/// call of it. `{D}` is for declarations before it.
const FRAME: &str = "declare namespace p = 'urn:p'; \
     {D} \
     declare function local:f($e, $o, $m, $s, $n, $ns) { {B} }; \
     local:f((), 5, (1, 2, 3), 'abc', <a x='1'><b>1</b><b>2</b></a>, (<p/>, <q>t</q>))";

/// Functions for the bodies to call.
const CALLED: &str = "declare function local:none() { () }; \
     declare function local:one($x) as xs:integer { $x + 1 }; \
     declare function local:many($x) { $x, $x }; \
     declare function local:fact($n as xs:integer) as xs:integer { \
       if ($n le 1) then 1 else $n * local:fact($n - 1) }; \
     declare function local:double($x as xs:double) as xs:double { $x * 2 }; \
     declare function local:strings($x) as xs:string* { $x ! string(.) }; \
     declare function local:str($x) as xs:string { $x }; \
     declare function local:dbl($x) as xs:double { $x }; \
     declare function local:item($x) { <i n='{$x}'>{$x}</i> }; \
     declare function local:items($x) { for $i in $x return local:item($i) }; \
     declare function local:attr($x) { attribute k { $x } }; \
     declare function local:fails($x) { if ($x = 2) then error(xs:QName('local:two'), 'two') \
       else $x };";

/// Expressions that give a value, one for each kind of step and for the
/// operators that have none yet, alone and one in another.
const VALUES: &[&str] = &[
    // Nothing, literals, variables.
    "()",
    "7",
    "'x'",
    "$e",
    "$o",
    "$m",
    "$s",
    "$n",
    "$ns",
    // Sequences.
    "($o, $m)",
    "($e, $e)",
    "($m, 'x', $n)",
    "($e, $o)",
    // Conditionals.
    "if ($o = 5) then $m else $e",
    "if ($e) then 1 else 2",
    "if ($n) then $s else $o",
    "if ($o = 5) then if ($s) then $o else 0 else ()",
    // Booleans.
    "$o = 5 and $m = 2",
    "$e or $o",
    "$s and $e",
    "not($m = 9)",
    "boolean($n)",
    "not($e)",
    "exists($e)",
    "exists($m)",
    "empty($m)",
    "empty($e)",
    "count($m)",
    "count($ns)",
    // `let`, `for` and `where`.
    "let $x := $m return ($x, $x)",
    "let $x as xs:integer+ := $m return sum($x)",
    "let $x := $o, $y := $x + 1 return $x * $y",
    "let $x := $e return count($x)",
    "for $x in $m return $x * 2",
    "for $x at $p in $m where $x gt 1 return $p",
    "for $x allowing empty in $e return count($x)",
    "for $x allowing empty at $p in $e return $p",
    "for $x in $m, $y in $m where $x lt $y return $x * $y",
    "for $x as xs:integer in $m return $x",
    "for $x in $m let $y := $x * $x where $y gt 1 return ($x, $y)",
    "for $x in $ns return name($x)",
    "for $x in $e return 1",
    "for $x in $m order by $x descending return $x",
    "for $x in $m count $c return $c",
    // Arithmetic.
    "$o + 1",
    "-$o",
    "+$o",
    "$o * $o - 1",
    "$e + 1",
    "$n/b[1] + 1",
    "$o div 2",
    "$o idiv 2",
    "1 + 2 * 3",
    "xs:date('2026-01-31') + xs:dayTimeDuration('P1D')",
    // Comparisons.
    "$m = 2",
    "$m = 9",
    "$o eq 5",
    "$e eq 1",
    "$o lt 3",
    "$n/b = '2'",
    "$m = (3, 4)",
    "$e = $m",
    "$m = $e",
    "$o = 1 to 9",
    "$s = 'abc'",
    "$n/@x = 1",
    "$n = '12'",
    // Types.
    "$m instance of xs:integer+",
    "$e instance of empty-sequence()",
    "$n instance of element(a)",
    "$o instance of xs:string",
    "($m, $s) instance of xs:integer+",
    // Built-in functions of none to six arguments.
    "string-length($s)",
    "concat($s, 'x', $o)",
    "substring($s, 2)",
    "string-join($m ! string(), '-')",
    "current-date() instance of xs:date",
    "tokenize('a b c')",
    "replace($s, 'B', 'x', 'i')",
    "concat($s, $s, $s, $s, $s, $s)",
    "true()",
    "upper-case($s)",
    "string($n)",
    "name($n)",
    "sum($m)",
    "reverse($m)",
    "subsequence($m, 2)",
    "data($n/b)",
    "head($m)",
    // Calls of declared functions.
    "local:none()",
    "local:one($o)",
    "local:many($m)",
    "local:many($e)",
    "local:fact(5)",
    "local:double($o)",
    "local:double(xs:untypedAtomic('2'))",
    "local:strings($m)",
    "local:one(local:one($o))",
    // Simple maps.
    "$m ! .",
    "$m ! (. + 1)",
    "$ns ! name(.)",
    "$m ! last()",
    "$m ! position()",
    "$m ! ($o, .)",
    "$e ! 1",
    "$m ! (if (. = 2) then () else .)",
    "$ns ! (for $x in $m return name(.) || $x)",
    "$m ! $m ! (. * 2)",
    // Constructors.
    "<e a='{$o}'>{$m}</e>",
    "<e>{$n}</e>",
    "<e>{$m ! <i>{.}</i>}</e>",
    "attribute a { $m }",
    "text { $m }",
    "text { $e }",
    "<e xmlns:q='urn:q' q:a='1'/>",
    "<p:e p:a='{$s}'/>",
    "<e>{attribute a { 1 }, 'x'}</e>",
    "element { concat('e', $o) } { $o }",
    "<e>{local:items($m)}</e>",
    "<e>{local:attr($o)}{local:item($s)}</e>",
    "<e>{for $x in $m return <i n='{$x}'/>}</e>",
    "<e>{if ($o) then attribute k { 'v' } else ()}text</e>",
    "<e>{$m}{$m}</e>",
    "<e>{$m, 'x'}</e>",
    "<e a='{$m}-{$e}-{$s}' b='' c='{$n/b}'/>",
    "<e>{$n/@x}<f>{$n/b/text()}</f></e>",
    "<e>{text { $s }, text { $e }, text { $m }}</e>",
    "<e>{let $x := <i/> return ($x, $x)}</e>",
    "<e>{$ns ! <w>{.}</w>}</e>",
    "<e>{$m ! local:item(.)}</e>",
    "<e xml:id=' a  b '/>",
    "attribute xml:id { ' a  b ' }",
    "<e>{<f>{<g>{$o}</g>}</f>}</e>",
    "<e>{()}</e>",
    "<e>{''}</e>",
    "<e>a{$o}b</e>",
    "document { <e>{$m}</e> }",
    "comment { $s }",
    "<e>{namespace q { 'urn:q' }}</e>",
    // Operators that run the old way, with the variables of the body.
    "$n/b[. = $o - 4]",
    "$m[. gt $o - 3]",
    "some $x in $m satisfies $x = $o - 2",
    "try { $o div 0 } catch * { $s }",
    "map { 'k': $m }?k",
    "[$o, $m](2)",
    "$s || $o",
    "let $f := function($x) { $x + $o } return $f(1)",
    "for $x in $m group by $g := $x mod 2 order by $g return count($x)",
    "typeswitch ($o) case xs:integer return 'i' default return 'd'",
    "$m ! (let $x := . return $n/b[$x])",
    "for $x in $m return $ns[$x]",
    // Nodes between atomic values, which are joined by a space only
    // where they follow one another.
    "$o, <a/>, $o",
    "$s, text { $s }, $s",
    "$o, $o, text { $e }, $o",
    "'', attribute a { 1 }, $o",
    // An attribute made on its own has a prefix for its namespace.
    "attribute Q{urn:x}a { $o }",
    "<e>{attribute Q{urn:x}a { $o }}</e>",
    "<e>{$e, attribute Q{urn:x}a { $o }}</e>",
    "let $a := attribute Q{urn:x}a { $o } return name($a)",
    // The namespaces an element has from the constructor around it.
    "let $x := <p:e>{if ($o) then <c/> else ()}</p:e> return $x/c ! in-scope-prefixes(.)",
    "let $x := <p:e>{<c/>}</p:e> return $x/c ! in-scope-prefixes(.)",
    "let $x := <p:e><c/></p:e> return $x/c ! in-scope-prefixes(.)",
    "let $x := <e xmlns:u='urn:u'>{$ns ! <c>{.}</c>}</e> return $x//* ! in-scope-prefixes(.)",
    // A result converted to the declared type.
    "local:str($s)",
    "local:dbl($o)",
    "local:dbl($n/b[1])",
    // A `for` clause with a score variable, which has no step.
    "for $x score $sc in $ns return ($sc, name($x))",
    "for $x score $sc in $ns let $y := $sc where $y ge 0 return $y",
    // A range is compared by its bounds.
    "$o = (1 to 100000000000)",
    "(1 to 100000000000) = $m",
];

/// Expressions that raise an error, in the same kinds of step.
const ERRORS: &[&str] = &[
    "error()",
    "1 div 0",
    "$m + 1",
    "$s + 1",
    "$n/b + 1",
    "<x>a</x> + 1",
    "-$s",
    "($o, error())",
    "for $x in $m return local:fails($x)",
    "let $x as xs:string := $o return $x",
    "for $x as xs:string in $m return $x",
    "for $x as xs:integer allowing empty in $e return 1",
    "xs:integer('x')",
    "if ($m) then 1 else 2",
    "$m and $o",
    "not($m)",
    "$m eq 1",
    "$o eq 'x'",
    "$o = 'x'",
    "$s lt 1",
    "local:one($s)",
    "local:one($m)",
    "local:double($s)",
    "local:fact($m)",
    "local:strings(local:fails(2))",
    "local:str($o)",
    "local:dbl($s)",
    "($o, $o, error()) + 1",
    ".",
    "$m ! error()",
    "$m ! (1 idiv (. - 2))",
    "substring($m, 1)",
    "string-length($m)",
    "<e>{$n/@x, $n/@x}</e>",
    "<e>{'x', $n/@x}</e>",
    "<e>{map { 'a': 1 }}</e>",
    "<e a='{error()}'/>",
    "<e>{error()}</e>",
    "<e>{$m ! local:fails(.)}</e>",
    "<e>{local:items(error())}</e>",
    "attribute xmlns { 'u' }",
    "text { map { 'a': 1 } }",
    "<e>{attribute a { $n }, attribute a { 1 }}</e>",
    "$n/b[error()]",
];

/// Where the value `{V}` of an expression goes: each is one way a step
/// is asked for its value, or passes it on.
const PLACES: &[&str] = &[
    // The whole value, as the body of the function and as an argument.
    "{V}",
    "count(({V}))",
    "local:many(({V}))",
    // Its effective boolean value.
    "if ({V}) then 'T' else 'F'",
    "not(({V}))",
    "({V}) and true()",
    "false() or ({V})",
    // One atomic value.
    "({V}) + 1",
    "-({V})",
    "({V}) eq 2",
    "2 lt ({V})",
    // Either side of a general comparison.
    "({V}) = 2",
    "2 = ({V})",
    "({V}) = ({V})",
    // Its type.
    "({V}) instance of xs:integer",
    "({V}) instance of node()*",
    // Its items, one at a time.
    "({V}) ! string(.)",
    "for $v in ({V}) return string($v)",
    "for $v at $p in ({V}) return $p",
    "({V}, 0, {V})",
    "({V}) ! last()",
    // A variable.
    "let $v := ({V}) return (count($v), $v)",
    "let $v as item()* := ({V}) return $v",
    // The content of a node.
    "<r>{{V}}</r>",
    "<r>{{V}}{{V}}</r>",
    "<r a='{{V}}'/>",
    "text { {V} }",
    "attribute r { {V} }",
    "<r>{if ($o) then ({V}) else ()}</r>",
    "<r>{for $i in (1, 2) return ({V})}</r>",
    "<r>{$ns ! ({V})}</r>",
    "<r>{let $v := 1 return ({V})}</r>",
    "<r><s>{{V}}</s></r>",
    "document { {V} }",
    // What reads only as far as it needs.
    "({V})[1]",
    "exists(({V}))",
    "head(({V}))",
];

/// The code of an error raised as `local:{name}`, as a host reads it.
fn local(name: &str) -> String {
    format!("Q{{http://www.w3.org/2005/xquery-local-functions}}{name}")
}

fn framed(body: &str) -> String {
    FRAME.replace("{D}", CALLED).replace("{B}", body)
}

#[test]
fn every_step_gives_its_value_in_every_place() {
    for v in VALUES {
        for place in PLACES {
            // The outcome may be an error, such as the effective boolean
            // value of three numbers: the same one both ways.
            let _ = both(&framed(&place.replace("{V}", v)));
        }
    }
}

#[test]
fn every_error_is_the_one_it_was_in_every_place() {
    for e in ERRORS {
        for place in PLACES {
            let _ = both(&framed(&place.replace("{V}", e)));
        }
        // And it is an error where the whole value is wanted.
        assert!(both(&framed(e)).is_err(), "{e}");
    }
}

#[test]
fn the_answers_are_what_they_were() {
    for (body, expected) in [
        ("$o + 1", "6"),
        ("$m ! (. + 1)", "2\n3\n4"),
        ("for $x at $p in $m where $x gt 1 return $p", "2\n3"),
        ("for $x allowing empty at $p in $e return $p", "0"),
        ("if ($e) then 1 else 2", "2"),
        ("$m = 2", "true()"),
        ("$e eq 1", ""),
        ("local:fact(5)", "120"),
        ("local:double(xs:untypedAtomic('2'))", "4.0e0"),
        ("$m ! last()", "3\n3\n3"),
        ("count(($m, $ns))", "5"),
        (
            "<e a='{$m}-{$e}-{$s}'>{$m}{$m}</e>",
            "<e a=\"1 2 3--abc\">1 2 31 2 3</e>",
        ),
        (
            "<e>{local:items($m)}</e>",
            "<e><i n=\"1\">1</i><i n=\"2\">2</i><i n=\"3\">3</i></e>",
        ),
        (
            "<e>{local:attr($o)}{local:item($s)}</e>",
            "<e k=\"5\"><i n=\"abc\">abc</i></e>",
        ),
        ("text { $m }", "1 2 3"),
        ("count(text { $e })", "0"),
        ("<e xml:id=' a  b '/>", "<e xml:id=\"a b\"/>"),
        ("<r>{text { $s }, text { $e }, $o, $o}</r>", "<r>abc5 5</r>"),
        ("<p:e p:a='{$s}'/>", "<p:e xmlns:p=\"urn:p\" p:a=\"abc\"/>"),
        ("<r>{$o, <a/>, $o}</r>", "<r>5<a/>5</r>"),
        ("<r>{$s, text { $s }, $s}</r>", "<r>abcabcabc</r>"),
        ("<r>{$o, $o, text { $e }, $o}</r>", "<r>5 5 5</r>"),
        ("local:dbl($o)", "5.0e0"),
        ("local:dbl($n/b[1])", "1.0e0"),
        ("local:str($s)", "\"abc\""),
        (
            "let $a := attribute Q{urn:x}a { $o } return name($a)",
            "\"ns0:a\"",
        ),
        (
            "let $x := <p:e>{if ($o) then <c/> else ()}</p:e> return $x/c ! in-scope-prefixes(.)",
            "\"xml\"\n\"p\"",
        ),
        // A shallow copy, as an XSLT host makes it, has the base URI of
        // its original.
        (
            "let $b := <a xml:base='http://example.org/x/'><b/></a>/b \
             let $c := (# urdr:copy-base-uri #) { ($b, element c { <d/> }) } \
             return string(base-uri($c))",
            "\"http://example.org/x/\"",
        ),
    ] {
        assert_eq!(value(&framed(body)), expected, "{body}");
    }
    let two = local("two");
    for (body, code) in [
        ("$m + 1", "err:XPTY0004"),
        ("if ($m) then 1 else 2", "err:FORG0006"),
        ("let $x as xs:string := $o return $x", "err:XPTY0004"),
        ("local:one($m)", "err:XPTY0004"),
        ("local:str($o)", "err:XPTY0004"),
        ("<e>{$n/@x, $n/@x}</e>", "err:XQDY0025"),
        ("<e>{'x', $n/@x}</e>", "err:XQTY0024"),
        ("<e>{map { 'a': 1 }}</e>", "err:XQTY0105"),
        (".", "err:XPDY0002"),
        ("for $x in $m return local:fails($x)", two.as_str()),
    ] {
        assert_eq!(error(&framed(body)), code, "{body}");
    }
}

#[test]
fn nothing_is_computed_that_was_not_computed_before() {
    // The taker of a sequence says when it has enough: what comes after
    // is not computed, so its error is not raised.
    for (body, expected) in [
        ("($m, error()) = 1", "true()"),
        ("(for $x in (1, 2, 0) return 10 idiv $x) = 10", "true()"),
        ("if (($n, error())) then 'T' else 'F'", "\"T\""),
        (
            "boolean(($ns ! (if (name(.) = 'q') then error() else .)))",
            "true()",
        ),
        ("($m ! (if (. = 3) then error() else .))[1]", "1"),
        ("exists(($o, error()))", "true()"),
        (
            "head(for $x in $m return if ($x = 2) then error() else $x)",
            "1",
        ),
        ("(($m, error()) ! (. * 2)) = 2", "true()"),
        ("some $x in ($m, error()) satisfies $x = 1", "true()"),
        // A mapping that reads the size, whose input is collected first.
        (
            "boolean($ns ! (if (position() = last()) then error() else .))",
            "true()",
        ),
        ("($m ! (if (. = last()) then error() else .)) = 1", "true()"),
        // What a call returned, handed on one item at a time.
        (
            "(for $x in local:many($m) return if ($x = 3) then error() else $x) = 1",
            "true()",
        ),
        // No value on the right: the left side is not computed.
        ("error() = $n/zzz", "false()"),
        ("error() = (for $x in $e return $x)", "false()"),
        ("error() = $e", "false()"),
        ("$m = (2, error())", "err"),
        ("if (($o, error())) then 'T' else 'F'", "err"),
        ("(error(), $m) = 1", "err"),
        ("$o = 5 or error()", "true()"),
        ("$o = 6 and error()", "false()"),
        ("if ($o = 5) then 1 else error()", "1"),
        ("let $x := error() return 1", "err"),
        ("for $x in $e return error()", ""),
        ("$e ! error()", ""),
        ("$e + error()", ""),
        ("error() + $e", "err"),
        ("$e eq error()", ""),
    ] {
        match both(&framed(body)) {
            Ok(v) => assert_eq!(v, expected, "{body}"),
            Err(_) => assert_eq!("err", expected, "{body}"),
        }
    }
}

#[test]
fn the_first_error_is_the_one_raised() {
    let code = |body: &str| error(&framed(body));
    // Operands and arguments from left to right, the condition before a
    // branch, the value of a `let` before what follows it.
    for (body, expected) in [
        (
            "error(xs:QName('local:a')) + error(xs:QName('local:b'))",
            "a",
        ),
        (
            "concat(error(xs:QName('local:a')), error(xs:QName('local:b')))",
            "a",
        ),
        (
            "local:many((error(xs:QName('local:a')), error(xs:QName('local:b'))))",
            "a",
        ),
        (
            "(error(xs:QName('local:a')), error(xs:QName('local:b')))",
            "a",
        ),
        (
            "if (error(xs:QName('local:a'))) then error(xs:QName('local:b')) else 1",
            "a",
        ),
        (
            "let $x := error(xs:QName('local:a')) return error(xs:QName('local:b'))",
            "a",
        ),
        (
            "for $x in ($m, error(xs:QName('local:a'))) return \
             if ($x = 2) then error(xs:QName('local:b')) else $x",
            "b",
        ),
        // An operand is read as far as its second value, which is the
        // error.
        ("($o, $o, error(xs:QName('local:a'))) + 1", "err:XPTY0004"),
        // The right side of a general comparison is read first.
        (
            "error(xs:QName('local:a')) = error(xs:QName('local:b'))",
            "b",
        ),
        // In a constructor: the name's check, the attributes, the
        // content, each part in its turn.
        (
            "<e a='{error(xs:QName('local:a'))}'>{error(xs:QName('local:b'))}</e>",
            "a",
        ),
        ("<e>{error(xs:QName('local:a'))}{$n/@x, $n/@x}</e>", "a"),
        (
            "<e>{$n/@x, $n/@x}{error(xs:QName('local:a'))}</e>",
            "err:XQDY0025",
        ),
        (
            "<e>{'x', $n/@x, error(xs:QName('local:a'))}</e>",
            "err:XQTY0024",
        ),
        (
            "<e>{local:items(($o, error(xs:QName('local:a'))))}{map { 1: 1 }}</e>",
            "a",
        ),
    ] {
        let expected = if expected.contains(':') {
            expected.to_owned()
        } else {
            local(expected)
        };
        assert_eq!(code(body), expected, "{body}");
    }
}

const CASELESS: &str =
    "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive";

/// A library module whose static context is not the main module's: a
/// namespace, a default collation and a decimal format of its own, and
/// the construction mode `{C}`.
const LIBRARY: &str = "module namespace m = 'urn:m'; \
     declare namespace only = 'urn:only'; \
     declare default collation '{COLLATION}'; \
     declare construction {C}; \
     declare decimal-format m:de decimal-separator = ',' grouping-separator = '.'; \
     declare function m:f($e, $o, $m, $s, $n, $ns) { {B} }; \
     declare function m:none() { () }; \
     declare function m:one($x) as xs:integer { $x + 1 }; \
     declare function m:item($x) { <i n='{$x}'>{$x}</i> }; \
     declare function m:items($x) { for $i in $x return m:item($i) }; \
     declare function m:fails($x) { if ($x = 2) then error(xs:QName('m:two'), 'two') else $x };";

/// Bodies for a function of a library module: its code runs in the
/// module's static context, and an error that leaves it is marked with
/// the module.
const IN_A_MODULE: &[&str] = &[
    "$o + 1",
    "$m ! (. + 1)",
    "for $x in $m return m:one($x)",
    "<e a='{$o}'>{$m}</e>",
    "<e>{m:items($m)}</e>",
    "m:items($m)",
    "if ($m = 2) then m:item($s) else ()",
    "$m + 1",
    "m:fails(2)",
    "$m ! m:fails(.)",
    "<e>{$m ! m:fails(.)}</e>",
    "<e>{$n/@x, $n/@x}</e>",
    "<e>{map { 1: 1 }}</e>",
    "if ($m) then 1 else 2",
    "m:one($s)",
    "error()",
    "text { $m }",
    "attribute a { $m }",
    "static-base-uri()",
    "<e>{<f/>}</e>/f/namespace-uri()",
    "$n/b ! (. + 1)",
    "let $x := m:none() return count($x)",
    // What only the module's static context says.
    "namespace-uri-from-QName(xs:QName(concat('only:', $s)))",
    "element { concat('only:', $s) } { $o }",
    "format-number(1234.5, '#.##0,0', 'm:de')",
    "$s = 'ABC'",
    "$s eq 'ABC'",
    "if ($s = 'ABC') then <same/> else <other/>",
    "compare($s, 'ABC')",
    "$m ! ($s = 'ABC')",
    // Nodes that cannot be added to every element.
    "$n/@x",
    "let $a := $n/@x return <e>{'x', $a}</e>",
    "let $a := $n/@x return $a",
    "for $a in ($n/@x, $n/@x) return $a",
    "$o ! (let $a := $n/@x return ($a, $a))",
    "let $a := map { 1: 1 } return <e>{$a}</e>",
    "<e>{$o}</e>",
    "<e>{$m ! <i>{.}</i>}</e>",
];

/// Where the main module puts the value `{V}` of the call.
const FROM_THE_MAIN_MODULE: &[&str] = &[
    "{V}",
    "count({V})",
    "if ({V}) then 'T' else 'F'",
    "{V} + 1",
    "{V} = 2",
    "{V} ! string(.)",
    "<r>{{V}}</r>",
    "<r a='{{V}}'/>",
    "declare function local:w() { {V} }; local:w()",
    "declare function local:w() { <w>{{V}}</w> }; local:w()",
    "declare function local:w() { for $i in (1, 2) return {V} }; <w>{local:w()}</w>",
    "declare function local:w() { if ({V}) then 'T' else 'F' }; local:w()",
    "declare function local:w() { try { {V} } catch * { $err:code } }; local:w()",
    "try { {V} } catch * { $err:code, $err:description, $err:line-number }",
    // The nodes the module's code makes, added by the main module's.
    "declare function local:w() { <w>{'x', {V}}</w> }; local:w()",
    "declare function local:w() { <w>{{V}, {V}}</w> }; local:w()",
    "declare function local:w($a) { <w>{'x', $a}</w> }; local:w({V})",
    "declare function local:w() { <w>{{V}}</w> }; \
     local:w()//* ! (. instance of element(*, xs:untyped))",
    "declare function local:w() { <w>{for $i in (1, 2) return {V}}</w> }; \
     local:w()//* ! (. instance of element(*, xs:untyped))",
];

#[test]
fn the_code_of_a_library_module_runs_in_its_own_context() {
    const CALL: &str = "m:f((), 5, (1, 2, 3), 'abc', <a x='1'><b>1</b><b>2</b></a>, (<p/>, <q/>))";
    let library = |body: &str, construction: &str| -> Libraries {
        let text: &'static str = Box::leak(
            LIBRARY
                .replace("{COLLATION}", CASELESS)
                .replace("{C}", construction)
                .replace("{B}", body)
                .into_boxed_str(),
        );
        Libraries(Box::leak(Box::new([("urn:m", text)])))
    };
    // The module strips types where the main module keeps them, and the
    // other way round: under the second, what the module's code makes
    // is not built into an element of the main module but copied there.
    for (main, module) in [("", "strip"), ("declare construction strip; ", "preserve")] {
        for body in IN_A_MODULE {
            let libraries = library(body, module);
            for from in FROM_THE_MAIN_MODULE {
                let q = format!(
                    "{main}import module namespace m = 'urn:m'; {}",
                    from.replace("{V}", CALL)
                );
                let _ = both_with(&q, &libraries, DynamicContext::default);
            }
        }
    }
    // The module's own namespace, decimal format and construction mode
    // are the ones its code runs under. (Its default collation is in the
    // bodies above, where the two ways agree on it.)
    for (body, expected) in [
        (
            "namespace-uri-from-QName(xs:QName(concat('only:', $s)))",
            "\"urn:only\"",
        ),
        ("format-number(1234.5, '#.##0,0', 'm:de')", "\"1.234,5\""),
        ("<e>{$o}</e> instance of element(*, xs:untyped)", "true()"),
        (
            "let $x := <e>{$o}</e> return $x instance of element(*, xs:untyped)",
            "true()",
        ),
    ] {
        let q = format!("import module namespace m = 'urn:m'; {CALL}");
        assert_eq!(
            both_with(&q, &library(body, "strip"), DynamicContext::default).unwrap(),
            expected,
            "{body}"
        );
    }
    assert_eq!(
        both(&framed(
            "let $x := <e>{$o}</e> return $x instance of element(*, xs:untyped)"
        ))
        .unwrap(),
        "false()"
    );
    // An error is marked with the module it left, and one of the main
    // module's own code is not.
    let libraries = library("$m + 1", "strip");
    let libraries = &libraries;
    // An error of adding the module's nodes to an element of the main
    // module is the main module's, whichever way the nodes get there.
    for (main, module) in [("", "strip"), ("declare construction strip; ", "preserve")] {
        // The attribute comes from an operator run the old way, and
        // from a variable of the module's code.
        for body in ["$n/@x", "let $a := $n/@x return $a"] {
            let e = both_with(
                &format!(
                    "{main}import module namespace m = 'urn:m'; \
                     declare function local:w() {{ <w>{{'x', {CALL}}}</w> }}; local:w()"
                ),
                &library(body, module),
                DynamicContext::default,
            )
            .unwrap_err();
            assert_eq!(e.code, "XQTY0024");
            assert_eq!(e.module(), None, "{main}{body}");
        }
        let e = both_with(
            &format!(
                "{main}import module namespace m = 'urn:m'; \
                 declare function local:w() {{ <w>{{{CALL}}}</w> }}; local:w()"
            ),
            &library("$m ! m:fails(.)", module),
            DynamicContext::default,
        )
        .unwrap_err();
        assert_eq!(
            e.module().map(|place| &*place.name),
            Some("urn:m"),
            "{main}"
        );
    }
    let inside = both_with(
        &format!("import module namespace m = 'urn:m'; {CALL}"),
        libraries,
        DynamicContext::default,
    )
    .unwrap_err();
    let outside = both_with(
        "import module namespace m = 'urn:m'; \
         declare function local:w() { (1, 2) + count(m:none()) }; local:w()",
        libraries,
        DynamicContext::default,
    )
    .unwrap_err();
    assert_eq!(inside.code, "XPTY0004");
    assert_eq!(outside.code, "XPTY0004");
    assert_eq!(inside.module().map(|place| &*place.name), Some("urn:m"));
    assert_eq!(outside.module(), None);
    // A function of the main module calls the module's, whose code
    // calls its own.
    let q = "import module namespace m = 'urn:m'; \
             declare function local:w($x) { count(m:items($x)) + m:one($x) }; local:w(4)";
    assert_eq!(
        both_with(q, libraries, DynamicContext::default).unwrap(),
        "6"
    );
}

#[test]
fn a_value_over_the_memory_limit_is_refused_where_it_was() {
    let limited = || DynamicContext {
        interrupt: Interrupt::with_memory_limit(None, None, Some(1 << 20)),
        ..DynamicContext::default()
    };
    // Two megabytes of text, and forty thousand elements.
    const LARGE: &[&str] = &[
        "string-join((1 to 200000) ! 'xxxxxxxxxx')",
        "(1 to 40000) ! <i>{.}</i>",
        "for $i in 1 to 200000 return 'xxxxxxxxxx'",
        "let $x := (1 to 200000) ! 'xxxxxxxxxx' return count($x)",
        "local:many((1 to 100000) ! 'xxxxxxxxxx')",
    ];
    for large in LARGE {
        for place in PLACES {
            let q = framed(&place.replace("{V}", large));
            let _ = both_with(&q, &NO_LIBRARIES, limited);
        }
        // Refused where the whole value is wanted.
        let whole = both_with(
            &framed(&format!("let $v := ({large}) return count($v)")),
            &NO_LIBRARIES,
            limited,
        );
        assert_eq!(
            whole.unwrap_err().prefixed_code(),
            "urdr:LIMT0001",
            "{large}"
        );
    }
    // And a value under the limit is not.
    assert_eq!(
        both_with(
            &framed("count((1 to 1000) ! 'xxxxxxxxxx')"),
            &NO_LIBRARIES,
            limited
        )
        .unwrap(),
        "1000"
    );
    // A range is compared by its bounds, not item by item.
    for body in ["$o = (1 to 100000000000)", "(1 to 100000000000) = $m"] {
        assert_eq!(
            both_with(&framed(body), &NO_LIBRARIES, limited).unwrap(),
            "true()",
            "{body}"
        );
    }
    // A value that a call makes too large out of arguments that are
    // not: 800,000 characters in 200,000 words are under the limit, and
    // twice the text, or the words as items of their own, are over it.
    let words = "aaa,".repeat(200_000);
    let given = || DynamicContext {
        context_item: Some(Item::Atomic(AtomicValue::string(words.as_str()))),
        ..limited()
    };
    for (body, expected) in [
        ("string-length($h)", "800000"),
        ("string-length(concat($h, $h))", "err"),
        ("let $x := concat($h, $h) return 1", "err"),
        ("if (concat($h, $h)) then 1 else 2", "1"),
        // `fn:count` reads its argument as a stream.
        ("count(tokenize($h, ','))", "200001"),
        ("string-join(tokenize($h, ','))", "err"),
        ("let $x := tokenize($h, ',') return 1", "err"),
        ("'zzz' = tokenize($h, ',')", "err"),
        ("tokenize($h, ',') = 'zzz'", "false()"),
        ("for $x in tokenize($h, ',') return ()", ""),
    ] {
        let q = format!("declare function local:f($h) {{ {body} }}; local:f(.)");
        match both_with(&q, &NO_LIBRARIES, given) {
            Ok(v) => assert_eq!(v, expected, "{body}"),
            Err(e) => {
                assert_eq!("err", expected, "{body}: {e:?}");
                assert_eq!(e.prefixed_code(), "urdr:LIMT0001", "{body}");
            }
        }
    }
}

#[test]
fn calls_are_counted_against_the_nesting_limit_as_before() {
    let counted = || DynamicContext {
        max_call_depth: Some(40),
        ..DynamicContext::default()
    };
    // Each calls itself `N` deep by another road through the steps.
    const RECURSIONS: &[&str] = &[
        "declare function local:f($n) { if ($n = 0) then 0 else 1 + local:f($n - 1) }; local:f(N)",
        "declare function local:f($n as xs:integer) as xs:integer { \
           if ($n = 0) then 0 else 1 + local:f($n - 1) }; local:f(N)",
        "declare function local:f($n) { <a>{ if ($n = 0) then () else local:f($n - 1) }</a> }; \
         count(local:f(N)//a)",
        "declare function local:f($n) { if ($n = 0) then 0 else \
           for $x in 1 let $y := local:f($n - 1) where $y ge 0 return $y + $x }; local:f(N)",
        "declare function local:f($n) { if ($n = 0) then 0 else (1 ! local:f($n - 1)) }; local:f(N)",
        "declare function local:f($n) { if ($n = 0) then () else \
           (attribute a { $n }, local:g($n - 1)) }; \
         declare function local:g($n) { <b>{ local:f($n) }</b> }; count(local:g(N)//b)",
        "declare function local:f($n) { if ($n = 0) then '' else \
           string(<a x='{local:f($n - 1)}'/>/@x) }; string-length(local:f(N))",
        "declare function local:f($n) { if ($n = 0) then 0 else \
           if (local:f($n - 1) = 0) then 0 else 1 }; local:f(N)",
        // An argument is computed before the call it is for is counted.
        "declare function local:g($x) { $x }; \
         declare function local:f($n) { if ($n = 0) then 0 else local:g(local:f($n - 1)) }; \
         local:f(N)",
        "declare function local:g($x) { <g>{$x}</g> }; \
         declare function local:f($n) { if ($n = 0) then () else <f>{local:g(local:f($n - 1))}</f> }; \
         count(local:f(N)//g)",
    ];
    // Forty calls, one in another, need more stack than a test thread
    // has in a build without optimization.
    let run = move || {
        for recursion in RECURSIONS {
            let mut stopped = None;
            for n in [1, 10, 19, 20, 38, 39, 40, 41, 80] {
                let q = recursion.replace('N', &n.to_string());
                let outcome = both_with(&q, &NO_LIBRARIES, counted);
                if let Err(e) = &outcome {
                    assert_eq!(e.prefixed_code(), "urdr:LIMT0002", "{q}");
                    stopped.get_or_insert(n);
                } else {
                    assert!(stopped.is_none(), "{q}: runs deeper than where it stopped");
                }
            }
            assert!(stopped.is_some(), "{recursion}: no limit");
        }
    };
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn a_plan_is_prepared_once_and_runs_either_way_after() {
    // The prepared bodies are kept with the plan. A run the old way,
    // before or after, neither makes nor disturbs them.
    let plan = plan(
        &framed("<e a='{$o}'>{local:items($m), local:fact($o)}</e>"),
        &NO_LIBRARIES,
    );
    let old = DynamicContext {
        old_evaluation: true,
        ..DynamicContext::default()
    };
    let expected = "<e a=\"5\"><i n=\"1\">1</i><i n=\"2\">2</i><i n=\"3\">3</i>120</e>";
    for dc in [
        &old,
        &DynamicContext::default(),
        &old,
        &DynamicContext::default(),
    ] {
        assert_eq!(evaluate(&plan, dc).unwrap(), expected);
    }
    // A copy of the plan prepares its own.
    let copy = plan.clone();
    assert_eq!(
        evaluate(&copy, &DynamicContext::default()).unwrap(),
        expected
    );
    assert_eq!(
        evaluate(&plan, &DynamicContext::default()).unwrap(),
        expected
    );
}

#[test]
fn every_variable_has_a_place_of_its_own() {
    // The items of a sequence are handed on one at a time, so the
    // variables of the expression that gives them are still read while
    // those of the expression that takes them are bound.
    for (body, expected) in [
        (
            "for $x in (for $y in $m return $y * 10) return $x + 1",
            "11\n21\n31",
        ),
        (
            "for $x in (for $x in $m return $x * 10) return $x + 1",
            "11\n21\n31",
        ),
        (
            "(for $y in $m let $z := $y * 2 return $z) ! (let $z := . return $z + 1)",
            "3\n5\n7",
        ),
        (
            "for $a in $m return (for $b in $m where $b lt $a return $a * 10 + $b)",
            "21\n31\n32",
        ),
        (
            "let $x := 1 return (let $x := $x + 1 return $x, $x)",
            "2\n1",
        ),
        (
            "for $x in $m return (let $m := $x * 2 return $m, count($m))",
            "2\n3\n4\n3\n6\n3",
        ),
        (
            "<e>{for $x in (for $y in $m return <i>{$y}</i>) return <j>{$x}</j>}</e>",
            "<e><j><i>1</i></j><j><i>2</i></j><j><i>3</i></j></e>",
        ),
        // A function that calls itself has a frame for each call.
        ("local:walk(3)", "3\n2\n1\n0\n1\n2\n3"),
    ] {
        let q = FRAME
            .replace(
                "{D}",
                "declare function local:walk($n) { \
                   if ($n = 0) then 0 else \
                   let $before := $n return ($before, local:walk($n - 1), $before) };",
            )
            .replace("{B}", body);
        assert_eq!(value(&q), expected, "{body}");
    }
}

#[test]
fn the_focus_is_the_one_of_the_step() {
    // A function body has no focus, whatever the caller has; a simple
    // map gives one to its right side and takes it away after.
    for (body, expected) in [
        (
            "$m ! (., $ns ! name(.), .)",
            "1\n\"p\"\n\"q\"\n1\n2\n\"p\"\n\"q\"\n2\n3\n\"p\"\n\"q\"\n3",
        ),
        (
            "$m ! (for $x in $ns ! name(.) return (., $x))",
            "1\n\"p\"\n1\n\"q\"\n2\n\"p\"\n2\n\"q\"\n3\n\"p\"\n3\n\"q\"",
        ),
        ("$ns ! local:name-of-focus()", "err"),
        ("$m ! local:one(.)", "2\n3\n4"),
        ("($m ! (. * 2)) ! (position(), last())", "1\n3\n2\n3\n3\n3"),
        (
            "<e>{$m ! <i p='{position()}' l='{last()}'>{.}</i>}</e>",
            "<e><i p=\"1\" l=\"3\">1</i><i p=\"2\" l=\"3\">2</i><i p=\"3\" l=\"3\">3</i></e>",
        ),
        (
            "$m ! (if (. = 2) then $ns ! position() else .)",
            "1\n1\n2\n3",
        ),
        ("($m ! .) = 2 and (($m ! (. * 2)) = 6)", "true()"),
        // In the content of an element too.
        ("<e>{$m ! <i/>, .}</e>", "err"),
        (
            "<e>{$m ! ($ns ! <i/>, .)}</e>",
            "<e><i/><i/>1<i/><i/>2<i/><i/>3</e>",
        ),
        (
            "<e>{$m ! <i p='{position()}' l='{last()}'/>}</e>",
            "<e><i p=\"1\" l=\"3\"/><i p=\"2\" l=\"3\"/><i p=\"3\" l=\"3\"/></e>",
        ),
    ] {
        let q = FRAME
            .replace(
                "{D}",
                &format!("{CALLED} declare function local:name-of-focus() {{ name(.) }};"),
            )
            .replace("{B}", body);
        match both(&q) {
            Ok(v) => assert_eq!(v, expected, "{body}"),
            Err(e) => {
                assert_eq!("err", expected, "{body}: {e:?}");
                assert_eq!(e.prefixed_code(), "err:XPDY0002");
            }
        }
    }
}

#[test]
fn attributes_come_first_as_xslt_has_them() {
    // `urdr:attributes-first`, which an XSLT host puts around the content
    // of an element: built into the element under its rules, and called
    // as a function anywhere else.
    const FIRST: &str = "Q{urn:urdr}attributes-first";
    let first = |content: &str| format!("{FIRST}(({content}))");
    for (body, expected) in [
        (
            format!(
                "<e>{{{}}}</e>",
                first("attribute a { 1 }, attribute a { 2 }, 'x'")
            ),
            "<e a=\"2\">x</e>",
        ),
        (
            format!(
                "<e>{{{}}}</e>",
                first("local:attr(1), local:attr($o), local:item($s)")
            ),
            "<e k=\"5\"><i n=\"abc\">abc</i></e>",
        ),
        (
            format!("<e>{{{}}}</e>", first("'x', attribute a { 1 }")),
            "err:XTDE0410",
        ),
        (
            format!(
                "<e>{{{}}}</e>",
                first("for $x in $m return attribute { 'a' || $x } { $x }")
            ),
            "<e a1=\"1\" a2=\"2\" a3=\"3\"/>",
        ),
        (
            format!(
                "<e>{{{}}}</e>",
                first(&format!(
                    "<f>{{{}}}</f>",
                    first("local:attr(1), local:attr(2)")
                ))
            ),
            "<e><f k=\"2\"/></e>",
        ),
        (
            format!(
                "count({})",
                first("attribute a { 1 }, attribute a { 2 }, 'x'")
            ),
            "2",
        ),
        (format!("document {{ {} }}", first("<a/>, 'x'")), "<a/>x"),
        // A text node ends the attributes as any other content does.
        (
            format!("<e>{{{}}}</e>", first("text { 'x' }, attribute a { 1 }")),
            "err:XTDE0410",
        ),
        (
            format!("<e>{{{}}}</e>", first("<f/>, attribute a { 1 }")),
            "err:XTDE0410",
        ),
        (
            format!(
                "<e>{{{}}}</e>",
                first("attribute a { 1 }, text { $e }, attribute b { 2 }, text { $s }")
            ),
            "<e a=\"1\" b=\"2\">abc</e>",
        ),
    ] {
        match both(&framed(&body)) {
            Ok(v) => assert_eq!(v, expected, "{body}"),
            Err(e) => assert_eq!(e.prefixed_code(), expected, "{body}: {e:?}"),
        }
    }
}

/// The declared functions of a plan.
fn functions(plan: &Op) -> Arc<[UserFunction]> {
    match &plan.kind {
        OpKind::Program { functions, .. } => Arc::clone(functions),
        other => panic!("no program: {other:?}"),
    }
}

/// How many functions of `plan` have a prepared body. It can be asked
/// once of a plan: a function without one has this mark instead after.
fn prepared(plan: &Op) -> usize {
    struct Mark;
    functions(plan)
        .iter()
        .filter(|f| f.kept.get_or_make(|| Mark).is_none())
        .count()
}

#[test]
fn only_a_run_under_the_3_1_rules_prepares_bodies() {
    let q = framed("local:item($s), <e>{local:items($m)}</e>");
    // `local:f`, `local:items` and `local:item`.
    let run = |dc: DynamicContext| {
        let plan = plan(&q, &NO_LIBRARIES);
        evaluate(&plan, &dc).unwrap_or_else(|e| panic!("{e:?}"));
        prepared(&plan)
    };
    assert_eq!(run(DynamicContext::default()), 3);
    // The old way prepares nothing.
    assert_eq!(
        run(DynamicContext {
            old_evaluation: true,
            ..DynamicContext::default()
        }),
        0
    );
    // Neither does XPath 1.0 compatibility mode or an older version of
    // the language, whose rules the steps do not have.
    assert_eq!(
        run(DynamicContext {
            xpath1_compatibility: true,
            ..DynamicContext::default()
        }),
        0
    );
    for version in [Version::V1_0, Version::V3_0] {
        assert_eq!(
            run(DynamicContext {
                version,
                ..DynamicContext::default()
            }),
            0,
            "{version:?}"
        );
    }
    assert_eq!(
        run(DynamicContext {
            version: Version::V4_0,
            ..DynamicContext::default()
        }),
        3
    );
}

#[test]
fn compatibility_mode_and_older_versions_keep_their_rules() {
    let compatible = || DynamicContext {
        xpath1_compatibility: true,
        ..DynamicContext::default()
    };
    for (q, expected) in [
        // Arithmetic on what `fn:number` makes of the operands.
        (
            "declare function local:f($s) { $s + 1 }; local:f('2')",
            "3.0e0",
        ),
        // A built-in takes the first of several items.
        (
            "declare function local:f($s) { string-length($s) }; local:f(('ab', 'c'))",
            "2",
        ),
        // A number and a string are compared as numbers.
        (
            "declare function local:f($s) { $s = 1 }; local:f('1')",
            "true()",
        ),
    ] {
        assert_eq!(
            both_with(q, &NO_LIBRARIES, compatible).unwrap(),
            expected,
            "{q}"
        );
    }
    // Before version 3.1 `fn:string-join` joined strings only.
    let q = "declare function local:f($x) { string-join($x, '-') }; local:f((1, 2))";
    assert_eq!(both(q).unwrap(), "\"1-2\"");
    let older = both_with(q, &NO_LIBRARIES, || DynamicContext {
        version: Version::V3_0,
        ..DynamicContext::default()
    });
    assert_eq!(older.unwrap_err().prefixed_code(), "err:XPTY0004");
}

#[test]
fn a_function_that_keeps_its_results_gives_the_same_nodes_again() {
    // Its calls from a prepared body go through the kept results too.
    let q = FRAME
        .replace(
            "{D}",
            "declare %Q{urn:urdr:internal}memo function local:kept($x) { <k>{$x}</k> }; \
             declare function local:made($x) { <k>{$x}</k> };",
        )
        .replace(
            "{B}",
            "local:kept($o) is local:kept($o), local:made($o) is local:made($o), \
             <e>{local:kept($o), local:kept($o)}</e>, count((local:kept($s), local:kept($s))/.), \
             (let $a := local:kept($m) let $b := local:kept($m) return $a is $b), \
             (let $a := local:made($m) let $b := local:made($m) return $a is $b)",
        );
    assert_eq!(
        value(&q),
        "true()\nfalse()\n<e><k>5</k><k>5</k></e>\n1\ntrue()\nfalse()"
    );
}

/// Cancels the query at the first `fn:trace`.
#[derive(Debug)]
struct Cancels(Arc<AtomicBool>);

impl TraceSink for Cancels {
    fn trace(&self, _label: &str, _value: &Sequence) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[test]
fn a_cancelled_query_stops_at_the_next_call() {
    // The host cancels while the body of `local:f` runs: the call that
    // comes next finds out, also a call from one prepared body to
    // another.
    let cancelling = || {
        let cancelled = Arc::new(AtomicBool::new(false));
        DynamicContext {
            interrupt: Interrupt::with(None, Some(Arc::clone(&cancelled))),
            trace: Some(Arc::new(Cancels(cancelled))),
            ..DynamicContext::default()
        }
    };
    // The host's flag is read at every 256th chance to stop, so a
    // thousand calls follow, in a simple map, which gives no chance of
    // its own.
    for body in [
        "trace(0, 'now'), $k ! local:one(.)",
        "<e>{trace(0, 'now'), $k ! local:item(.)}</e>",
        "let $x := trace(0, 'now') return $k ! (local:one(.) + $x)",
    ] {
        let q = format!(
            "declare function local:one($x) {{ $x + 1 }}; \
             declare function local:item($x) {{ <i>{{$x}}</i> }}; \
             declare function local:f($k) {{ {body} }}; count(local:f(1 to 1000))"
        );
        let e = both_with(&q, &NO_LIBRARIES, cancelling).unwrap_err();
        assert_eq!(e.prefixed_code(), "urdr:CANC0001", "{body}");
    }
}

#[test]
fn maps_rise_out_of_an_element_as_an_xslt_host_has_them() {
    // Under `LowerOptions::rising_maps` a map with the host's key is not
    // content: it comes after the element its constructor makes.
    const RISING: &[&str] = &[
        "<e>{map { '#rise': 1 }, $o}</e>",
        "<e>{$o}<f>{map { '#rise': 1 }}</f></e>",
        "<e>{local:rises($m)}</e>",
        "<e>{for $x in $m return (map { '#rise': $x }, <i>{$x}</i>)}</e>",
        "<e>{map { 'other': 1 }}</e>",
    ];
    let declared =
        format!("{CALLED} declare function local:rises($x) {{ $x ! map {{ '#rise': . }} }};");
    for rising in RISING {
        for place in PLACES {
            let q = FRAME
                .replace("{D}", &declared)
                .replace("{B}", &place.replace("{V}", rising));
            let plan = plan_with(&q, &NO_LIBRARIES, Some("#rise"));
            let _ = both_ways(&plan, &q, DynamicContext::default);
        }
    }
    for (body, expected) in [
        ("count(<e>{map { '#rise': 1 }, $o}</e>)", "2"),
        ("count(<e>{$o}<f>{local:rises($m)}</f></e>)", "4"),
        (
            "let $x := <e>{local:rises($o), $s}</e> return ($x[1], count($x))",
            "<e>abc</e>\n2",
        ),
        (
            "for $x in <e>{$o}{map { '#rise': 1 }}</e> return $x instance of map(*)",
            "false()\ntrue()",
        ),
    ] {
        let q = FRAME.replace("{D}", &declared).replace("{B}", body);
        let plan = plan_with(&q, &NO_LIBRARIES, Some("#rise"));
        assert_eq!(
            both_ways(&plan, &q, DynamicContext::default).unwrap(),
            expected,
            "{body}"
        );
    }
}

#[test]
fn copied_nodes_keep_the_namespaces_the_prolog_says() {
    // A node built straight into an element is the node its copy would
    // be only where a copy keeps and inherits namespaces; under every
    // other mode it is built apart and copied, as before.
    const BODIES: &[&str] = &[
        "let $x := <e xmlns:u='urn:u'>{if ($o) then <c/> else ()}</e> \
         return $x/c ! in-scope-prefixes(.)",
        "let $x := <e xmlns:u='urn:u'>{for $i in $m return <c>{$i}</c>}</e> \
         return $x/c[1] ! in-scope-prefixes(.)",
        "let $x := <e xmlns:u='urn:u'>{$m ! <c>{.}</c>}</e> \
         return $x/c[1] ! in-scope-prefixes(.)",
        "let $x := <e xmlns:u='urn:u'>{local:item($o)}</e> return $x/i ! in-scope-prefixes(.)",
        "let $x := <e xmlns:u='urn:u'>{local:items($m)}</e> \
         return $x/i[1] ! in-scope-prefixes(.)",
        "let $y := <y xmlns:v='urn:v'><z/></y> \
         let $x := <e xmlns:u='urn:u'>{$y/z}</e> return $x/z ! in-scope-prefixes(.)",
        "let $x := <p:e>{($o, <c/>)}</p:e> return $x/c ! in-scope-prefixes(.)",
    ];
    let mut seen = std::collections::BTreeSet::new();
    for mode in [
        "preserve, inherit",
        "preserve, no-inherit",
        "no-preserve, inherit",
        "no-preserve, no-inherit",
    ] {
        for body in BODIES {
            let q = FRAME
                .replace("{D}", &format!("declare copy-namespaces {mode}; {CALLED}"))
                .replace("{B}", body);
            seen.insert((*body, value(&q)));
        }
        let q = FRAME
            .replace("{D}", &format!("declare copy-namespaces {mode}; {CALLED}"))
            .replace("{B}", BODIES[0]);
        // The inner element has the namespace from the constructor
        // around it, by its own right or handed down, unless a copy
        // neither keeps nor inherits.
        let expected = if mode == "no-preserve, no-inherit" {
            "\"xml\""
        } else {
            "\"u\"\n\"xml\""
        };
        let mut prefixes: Vec<String> = value(&q).lines().map(str::to_owned).collect();
        prefixes.sort();
        assert_eq!(prefixes.join("\n"), expected, "{mode}");
    }
    // The modes are told apart by these bodies.
    assert!(seen.len() > BODIES.len(), "{seen:?}");
}
