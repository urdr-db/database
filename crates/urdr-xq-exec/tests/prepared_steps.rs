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
use urdr_xq_exec::{
    DynamicContext, DynamicError, ErrorPlace, ErrorPlaces, Interrupt, TraceSink, evaluate_kept,
    evaluate_to_document, evaluate_to_sequence, evaluate_updating,
};
use urdr_xq_plan::Span;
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
    // These tests build trees on every core for minutes.
    crate::counting_trees::wait();
    let new = evaluate(plan, &dc());
    let old = evaluate(
        plan,
        &DynamicContext {
            old_evaluation: true,
            ..dc()
        },
    );
    assert_eq!(new, old, "the two ways differ for\n{q}");
    // And on several threads what it gives on one
    // (`DynamicContext::cores`), with threads started for every loop
    // that has two turns.
    let on = |threads: usize| {
        evaluate(
            plan,
            &DynamicContext {
                cores: std::num::NonZeroUsize::new(threads),
                cores_from: Some(0),
                ..dc()
            },
        )
    };
    let one = on(1);
    for threads in [2, 4] {
        assert_eq!(
            on(threads),
            one,
            "{threads} threads and one differ for\n{q}"
        );
    }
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
       else $x }; \
     declare function local:same($x) { $x = 'ABC' }; \
     declare variable $g := (1, 2, 3); \
     declare variable $g1 := 'abc'; \
     declare variable $ge := (); \
     declare variable $gn := <r y='2'><s>1</s><s>2</s><t/></r>; \
     declare variable $gp := parse-xml('<r y=\"2\"><s>1</s><s>2</s><t><s>3</s></t></r>'); \
     declare variable $gbad := error(xs:QName('local:g'), 'g'); \
     declare variable $gbig := (1 to 25000) ! 'xxxxxxxxxx'; \
     declare variable $gmany := \
       let $a := '<i/><i/><i/><i/><i/><i/><i/><i/>' \
       let $b := concat($a, $a, $a, $a, $a, $a, $a, $a) \
       let $c := concat($b, $b, $b, $b, $b, $b, $b, $b) \
       return parse-xml('<r>' || $c || '</r>')/r; \
     declare function local:global() { $g, $g1 };";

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
    // `try` and `catch`.
    "try { $m } catch * { $s }",
    "try { $o div 0 } catch * { $err:code, $err:description, $err:value, $err:module, $err:line-number, $err:column-number, $err:additional }",
    "try { error(xs:QName('local:x'), 'msg', $m) } catch local:x { $err:value, $err:description }",
    "try { $m ! (10 idiv (. - 2)) } catch err:FOAR0001 { 'zero' } catch * { 'other' }",
    "try { $s + 1 } catch err:FOAR0001 { 'zero' } catch err:XPTY0004 | err:FORG0001 { 'type' }",
    "try { try { $s + 1 } catch err:FOAR0001 { 'zero' } } catch * { 'outer' }",
    "try { local:fails(2) } catch * { $err:code }",
    "try { local:fact(3) } catch * { 0 }",
    "try { <e>{$n/@x, $n/@x}</e> } catch * { <caught>{$err:code}</caught> }",
    "<e>{try { $m, error() } catch * { <c/>, $o }}</e>",
    "try { $o } catch * { error() }",
    "try { $e } catch * { 1 }",
    "for $x in $m return try { 10 idiv ($x - 2) } catch * { $x }",
    "$m ! (try { 10 idiv (. - 2) } catch * { . }, .)",
    "try { $m ! (10 idiv (. - 2)) } catch * { $m }, $o",
    "let $x := try { error() } catch * { $m } return ($x, $o)",
    "try { local:many(local:fails(2)) } catch * { ($o, $m) }",
    "(try { local:one(local:fails(2)) } catch * { $o }) + local:one($o)",
    "try { $ns ! (let $x := name(.) return local:fails(2)) } catch * { $ns ! name(.) }",
    "for $x in $m return (try { <e>{local:fails($x)}</e> } catch * { <c>{$x}</c> }, $x)",
    "try { local:one($s) } catch * { local:one($o) }",
    "try { (# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { error() } } catch * { $s = 'ABC' }",
    // `typeswitch`.
    "typeswitch ($n) case $a as element(a) return name($a) case element(b) return 'b' default return 'd'",
    "typeswitch ($ns) case $v as element()+ return count($v) default $d return count($d)",
    "typeswitch ($e) case empty-sequence() return 'none' default return 'some'",
    "typeswitch ($s) case xs:integer | xs:string return 'is' default $d return $d",
    "typeswitch ($s) case xs:integer return 'i' default $d return ($d, $d)",
    "typeswitch ($n/b[1]) case element(a) return 'a' case element(b) return 'b' case element(c) return 'c' default return 'd'",
    "$ns ! (typeswitch (.) case element(p) return 'p' case element(q) return 'q' case $x as node() return name($x) default return 'd')",
    "($ns, $n, $o, $n/b) ! (typeswitch (.) case element(p) return 'p' case element(b) return 'b' case $x as element() return name($x) default return 'd')",
    "<e>{typeswitch ($n) case $a as element(a) return (<w>{$a/b}</w>, $a/@x) default return ()}</e>",
    "<e>{$ns ! (typeswitch (.) case element(p) return <P/> case element(q) return local:item($o) default return ())}</e>",
    "<e>{typeswitch ($o) case $v as xs:integer return attribute a { $v } default return ()}</e>",
    "typeswitch ($m) case $v as xs:integer+ return ($v, $v) default return ()",
    "typeswitch ($o) case $v as xs:integer return typeswitch ($s) case $w as xs:string return ($v, $w) default return $v default return ()",
    "typeswitch (local:many($o)) case $v as xs:integer return 'one' case $v as xs:integer+ return count($v) default return ()",
    // `some` and `every`.
    "every $x in $m satisfies $x lt $o",
    "some $x in $m, $y in $m satisfies $x + $y = 6",
    "every $x in $m, $y in ($x, $o) satisfies $y ge $x",
    "some $x in $e satisfies error()",
    "every $x in $e satisfies error()",
    "some $x as xs:integer in $m satisfies $x = 2",
    "every $x in $ns satisfies name($x) = ('p', 'q')",
    "$m ! (some $x in $m satisfies $x gt .)",
    "some $x in $m satisfies (every $y in $m satisfies $y le $x)",
    "every $x in $m satisfies $x",
    "some $x in local:many($m) satisfies local:one($x) = 4",
    "(some $x in $m satisfies $x = 2, typeswitch ($o) case $x as xs:integer return $x default return 0)",
    // Maps.
    "map { 'a': $o }",
    "map { 'a': $o, 'b': $m, $s: $n }?*",
    "map { $o: $s }",
    "map { $n/b[1]: 1 }",
    "map { }",
    "map { 'a': map { 'b': $m } }?a?b",
    "map:size(map { 1: $e, 2: $m })",
    "let $k := map { 'x': $ns } return count($k?x)",
    "map { local:one($o): local:many($m) }?6",
    "$m ! map { .: . * 2 }?*",
    // Document nodes.
    "document { $ns, $s }",
    "document { local:items($m) }",
    "document { for $x in $m return <i>{$x}</i> }/i[2]",
    "<e>{document { <a/>, $s, <b>{$o}</b> }}</e>",
    "<e>{$o, document { $s }, $o}</e>",
    "<e>{document { document { <a/> } }}</e>",
    "count(document { $e }/node())",
    "let $d := document { <r>{$m ! <i>{.}</i>}</r> } return $d/r/i[last()]",
    "<e>{attribute a { 1 }, document { 'x' }}</e>",
    "document { $n/b } instance of document-node()",
    "<e>{document { $m ! <i>{.}</i> }, document { () }, document { $s }}</e>",
    "<e>{if ($o) then document { local:item($s) } else ()}</e>",
    "document { typeswitch ($o) case xs:integer return <i/> default return () }",
    "document { try { local:fails(2) } catch * { <c/> } }",
    // A default collation of its own.
    "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { $s = 'ABC', $s eq 'ABC', compare($s, 'ABC') }",
    "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { $m ! ($s = 'ABC') }, $s = 'ABC'",
    "<e>{(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { if ($s = 'ABC') then <same/> else <other/> }}</e>",
    "for $x in (# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { ($s, 'ABC') } return $x = 'abc'",
    "((# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { ($s, 'ABC') }) ! (. = 'abc')",
    "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { local:same($s), $s = 'ABC' }",
    "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { (# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/codepoint #) { $s = 'ABC' }, $s = 'ABC' }",
    "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { some $x in ('X', 'ABC') satisfies $x = $s }",
    "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { typeswitch ($s) case $v as xs:string return $v = 'ABC' default return () }",
    "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { try { error() } catch * { $s = 'ABC' } }",
    "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { distinct-values(($s, 'ABC', 'x')) }",
    // Global variables.
    "$g",
    "$g1",
    "$ge",
    "$gn",
    "($g, $g1, $ge)",
    "$g ! (. + 1)",
    "for $x in $g return $x * 2",
    "$g = 2",
    "2 = $g",
    "$g1 = 'abc'",
    "$ge = 1",
    "$g1 || 'x'",
    "$ge + 1",
    "let $x := $g return count($x)",
    "local:many($g)",
    "local:global()",
    "<e>{$gn}</e>",
    "<e>{$g}</e>",
    "$gn ! @y",
    "try { $gbad } catch * { $g1 }",
    "some $x in $g satisfies $x = 2",
    "typeswitch ($g) case xs:integer+ return $g1 default return $ge",
    // Axis steps from the context node.
    "$n ! @x",
    "$n ! @nope",
    "$n ! @*",
    "$n ! b",
    "$n ! child::node()",
    "$n ! *",
    "$n ! self::a",
    "$n ! self::b",
    "$n ! self::node()",
    "$n ! descendant::text()",
    "$n ! descendant::b",
    "$n ! descendant-or-self::node()",
    "$n ! descendant-or-self::*",
    "$n ! ..",
    "$n ! b ! ..",
    "$n ! b ! parent::a",
    "$n ! b ! parent::b",
    "$n ! b ! ancestor::*",
    "$n ! b ! ancestor::node()",
    "$n ! b ! text() ! ancestor-or-self::node()",
    "$n ! b ! ancestor-or-self::b",
    "$n ! b ! preceding-sibling::b",
    "$n ! b ! following-sibling::*",
    "$n ! b ! text() ! preceding::node()",
    "$n ! b ! following::node()",
    "$n ! @x ! ..",
    "$n ! @x ! self::attribute()",
    "$n ! @x ! following-sibling::node()",
    "$n ! @x ! preceding::node()",
    "$n ! (@x, b, @x)",
    "$n ! (b ! ..)",
    "$n ! b ! (.. ! @x)",
    "$ns ! self::q ! text()",
    "$ns ! self::*",
    "$gn ! s ! following-sibling::t",
    "$gn ! * ! preceding-sibling::*",
    "$n ! (@x = '1')",
    "$n ! (b = 2)",
    "$n ! (2 = b)",
    "$n ! (b = b)",
    "$n ! (@x + 1)",
    "$n ! b ! (preceding-sibling::b = 1)",
    "$n ! b ! (if (preceding-sibling::b) then 'later' else 'first')",
    "$n ! (if (@x) then 'has' else 'none')",
    "$n ! (if (@nope) then 'has' else 'none')",
    "$n ! exists(@x)",
    "$n ! count(b)",
    "$n ! string(@x)",
    "$n ! (@x eq '1')",
    "$n ! (b ! text() ! string(..))",
    "$n ! b[2]",
    "$n ! b ! preceding-sibling::b[1]",
    "<e>{$n ! @x}{$n ! b}</e>",
    "<e>{$n ! b ! ancestor::*}</e>",
    "$n ! b ! local:item(preceding-sibling::b)",
    "$n ! (let $p := b return $p ! ..)",
    "$n ! (for $c in b return $c ! following-sibling::b)",
    "$n ! (some $c in b satisfies $c ! (. = 2))",
    "$n ! (typeswitch (@x) case attribute() return 'a' default return 'd')",
    "$n ! (try { b ! (. + 1) } catch * { ancestor-or-self::a ! @x })",
    "$n ! b ! map { 'p': .., 's': following-sibling::b }?*",
    // Predicates on an axis step: a position, the first few, the truth
    // of what is never a number, and a value that may be one.
    "$n ! b[1]",
    "$n ! b[3]",
    "$n ! b[0]",
    "$n ! b[position() le 1]",
    "$n ! b[position() lt 2]",
    "$n ! b[position() le 0]",
    "$n ! b[position() le 5]",
    "$n ! b[. = 2]",
    "$n ! b[. = 1][1]",
    "$n ! b[1][. = 2]",
    "$n ! b[. = 2][1]",
    "$n ! b[2][1]",
    "$n ! b[1][2]",
    "$n ! b[last()]",
    "$n ! b[last() - 1]",
    "$n ! b[position() = last()]",
    "$n ! b[last()][1]",
    "$n ! b[1][last()]",
    "$n ! b[last()][last()]",
    "$n ! b[position() lt last()][last()]",
    "$n ! b[position() le 1][last()]",
    "$n ! b[last()][0]",
    "$n ! b[text()]",
    "$n ! b[@nope]",
    "$n ! b[..]",
    "$n ! b[../@x]",
    "$n ! b[../@x][2]",
    "$n ! b[local:one(0)]",
    "$n ! b[local:one(1)]",
    "$n ! b[local:none()]",
    "$n ! b[$o]",
    "$n ! b[$o - 3]",
    "$n ! b[$s]",
    "$n ! b[$e]",
    "$n ! b[$n]",
    "$n ! b['']",
    "$n ! b[1.0]",
    "$n ! b[2.5]",
    "$n ! b[2e0]",
    "$n ! b[xs:double('NaN')]",
    "$n ! b[true()]",
    "$n ! b[false()]",
    "$n ! b[position()]",
    "$n ! b[position() = 2]",
    "$n ! b[position() mod 2]",
    "$n ! b[not(. = 1)]",
    "$n ! b[. = 1 or . = 2]",
    "$n ! b[. = 1 and position() = 1]",
    "$n ! b[. instance of element(b)]",
    "$n ! b[some $x in $m satisfies $x = .]",
    "$n ! b[. is ../b[2]]",
    "$n ! b[if (. = 1) then 2 else 1]",
    "$n ! b[($e, 2)]",
    "$n ! b[(., 1)]",
    "$n ! b[count(preceding-sibling::b)]",
    "$n ! b[count(preceding-sibling::b) + 1]",
    "$n ! self::a[b[2]]",
    "$n ! self::a[b[3]]",
    "$n ! self::*[@x = '1']",
    "$n ! @x[. = '1']",
    "$n ! @*[1]",
    "$n ! @*[last()]",
    "$n ! descendant::b[2]",
    "$n ! descendant::b[. = 2]",
    "$n ! descendant::text()[last()]",
    "$n ! descendant-or-self::*[1]",
    "$n ! descendant-or-self::*[position() le 2]",
    "$n ! descendant-or-self::node()[self::text()][2]",
    // On a reverse axis the nodes are numbered from the nearest and
    // given in document order.
    "$n ! b ! text() ! ancestor::*[1]",
    "$n ! b ! text() ! ancestor::*[2]",
    "$n ! b ! text() ! ancestor::*[3]",
    "$n ! b ! text() ! ancestor::*[last()]",
    "$n ! b ! text() ! ancestor::*[@x]",
    "$n ! b ! text() ! ancestor::*[@x][1]",
    "$n ! b ! text() ! ancestor::*[1][@x]",
    "$n ! b ! text() ! ancestor-or-self::node()[self::b]",
    "$n ! b ! text() ! ancestor::*[position() le 1]",
    "$n ! b ! text() ! ancestor::*[position() le 2]",
    "$n ! b ! text() ! ancestor::node()[position() lt last()]",
    "$n ! b ! text() ! ancestor::node()[position() lt last()][last()]",
    "$n ! b ! text() ! ancestor::node()[last()][1]",
    // Several nodes left by a predicate that reads the size, on a
    // reverse axis: they come in document order.
    "$n ! b ! text() ! ancestor::node()[last() gt 1]",
    "$n ! b ! text() ! ancestor-or-self::node()[position() lt last()]",
    "$n ! b ! text() ! ancestor-or-self::node()[last() gt 1][. ne '']",
    "$gn ! t ! preceding-sibling::*[position() le last()]",
    "$gn ! t ! preceding-sibling::*[last() gt 1][. ne '0']",
    "$gp//t/s ! ancestor::*[last() gt 1]",
    // A path from the context item or from the root hands its nodes on
    // as they come: who takes them reads the focus of the path, not of
    // its step.
    "$n ! (for $x in ./b return name(.))",
    "$n ! (for $x in ./b[. = 2] return (name(.), string($x)))",
    "$n ! (some $x in ./b satisfies name(.) = 'a')",
    "$n ! (every $x in ./b satisfies name(.) = 'b')",
    "$n ! (./b ! name(..), name(.))",
    "$gp ! (for $x in /r return (name($x), count(.)))",
    "$gp/r/s ! (for $x in /r return (string(.), name($x)))",
    "$gp/r/s ! (for $x in /descendant::t return (string(.), name($x)))",
    "$gp/r/t ! (some $x in /r satisfies name(.) = 't')",
    "$gp/r/t ! (every $x in /r satisfies name(.) = 'r')",
    "$gp/r/s ! (/r ! name(.), string(.))",
    "$gp/r/s ! (for $x in /r[@y] return (string(.), name($x)))",
    "$gp/r/s ! (for $x in /r/t return (string(.), name($x)))",
    "$n/b ! (for $x in ./text() return (name(.), string($x)))",
    // Nothing to filter: the position and the other side of a comparison
    // are not computed.
    "$e[$o idiv 0]",
    "$e[local:fails(2)]",
    "$e[. = ($o idiv 0)]",
    "$e[. = local:fails(2)]",
    "$e/b[. = local:fails(2)]",
    // A position computed once, and a comparison a table of values may
    // answer.
    "$e[$o - 4]",
    "$m[$o - 3]",
    "$m[$o - 3.5]",
    "$m[$o]",
    "$g[$o - 2]",
    "$e[. = $o]",
    "$m[. = $o - 3]",
    "$ns[. = 't'][1]",
    "($m[. = 2])[1]",
    "($m[. = (2, 3)])[last()]",
    "$n/b[. = '2']/text()",
    "$n/b[. = ('1', '2')][2]/text()",
    "$n ! b ! text() ! ancestor-or-self::node()[local:one(0)]",
    "$n ! b ! text() ! ancestor-or-self::node()[local:one(1)]",
    "$n ! b ! text() ! ancestor::*[true()]",
    "$n ! b ! text() ! ancestor::*[position() = 2 or @nope]",
    "$n ! b ! text() ! preceding::node()[2]",
    "$n ! b ! text() ! preceding::node()[position() le 2]",
    "$n ! b ! preceding-sibling::b[. = 1]",
    "$n ! b ! preceding-sibling::b[last()]",
    "$n ! b ! preceding-sibling::b[0]",
    "$gn ! t ! preceding-sibling::*[1]",
    "$gn ! t ! preceding-sibling::*[2]",
    "$gn ! t ! preceding-sibling::*[last()]",
    "$gn ! t ! preceding-sibling::*[. = 1]",
    "$gn ! t ! preceding-sibling::*[position() = last()][1]",
    "$gn ! t ! preceding-sibling::*[position() le 1]",
    "$gn ! t ! preceding-sibling::*[$o - 3]",
    "$gn ! t ! preceding-sibling::s[. = 2][1]",
    "$gn ! t ! (preceding-sibling::s[1] = 2)",
    "$gn ! t ! ..[@y]",
    "$gn ! t ! parent::r[@y = '2']",
    "$gn ! t ! parent::r[@y = '3']",
    "$gn ! t ! parent::*[local:same('ABC')]",
    "$n ! (if (b[. = 2]) then 1 else 2)",
    "$n ! (if (b[3]) then 1 else 2)",
    "$n ! exists(b[3])",
    "$n ! (b[2] = 2)",
    "$n ! (b[1] + 1)",
    "$n ! (for $c in b[position() le 2] return $c ! string())",
    "$n ! (some $c in b[. = 2] satisfies $c is b[2])",
    "<e>{$n ! b[2]}</e>",
    "<e>{$n ! b ! text() ! ancestor::*[1]}</e>",
    "$n ! b ! local:item(preceding-sibling::b[1])",
    "$n ! b ! map { 'p': ..[@x], 'f': following-sibling::b[1] }?*",
    "$n ! (try { b[. + 1 = 3] } catch * { 0 })",
    "$n/b[position() le 1]",
    "$n/b/text()[1]",
    "$n/b/..[@x]",
    "$n/b/preceding-sibling::b[1]",
    "$n/b/ancestor::*[1]",
    "$n/b[2]/preceding-sibling::b[last()]/text()",
    // Filters.
    "$m[2]",
    "$m[0]",
    "$m[4]",
    "$e[1]",
    "$o[1]",
    "$o[2]",
    "$m[1][1]",
    "$m[2][1]",
    "$m[1][2]",
    "$m[. gt 1]",
    "$m[. gt 1][1]",
    "$m[. gt 1][last()]",
    "$m[. gt 1][. lt 3]",
    "$m[last()]",
    "$m[last()][1]",
    "$m[last()][last()]",
    "$m[position() lt last()][last()]",
    "$m[position() le 2]",
    "$m[position() lt 3][2]",
    "$m[position() le 2][last()]",
    "$m[position() gt 1]",
    "$m[position() le 0]",
    "$m[. = 2]",
    "$m[. = 2][1]",
    "$m[. = (2, 3)][last()]",
    "$m[$o - 3]",
    "$m[$o - 3][1]",
    "$m[$o]",
    "$m[local:one(1)]",
    "$m[local:none()]",
    "$m[. mod 2]",
    "$m[.]",
    "reverse($m)[.]",
    "$m[3 - .]",
    "$m[true()]",
    "$m[false()]",
    "$m['a']",
    "$m[()]",
    "$m[$n]",
    "$m[$s]",
    "$m[1.0]",
    "$m[1.5]",
    "$m[. ge 2 and . le 2]",
    "$m[not(. = 2)]",
    "$m[. instance of xs:integer]",
    "$m[some $x in $m satisfies $x gt .]",
    "$m[if (. = 1) then 3 else ()]",
    "(1 to 10)[. mod 2 eq 0]",
    "(1 to 10)[. gt 5][2]",
    "(1 to 10)[position() gt 8]",
    "(1 to 10)[last()]",
    "(1 to 10)[last() - 1]",
    "(1 to 10)[position() = (2, 4)]",
    "(1 to 10)[position() ge 9][1]",
    "(1 to 1000000)[3]",
    "(1 to 1000000)[position() le 2]",
    "(1 to 1000000)[. gt 5][position() le 2]",
    "(1, 2, error())[2]",
    "(1, 2, error())[position() le 2]",
    "(1, error())[1]",
    "(1, error())[. gt 0][1]",
    "(error(), 1)[0]",
    "(error(), 1)[position() le 0]",
    "$m[local:fails(.)][1]",
    "$s[2][error()]",
    "($n/b)[last()]",
    "($n/b)[. = 2]",
    "($n/b)[text()][2]",
    "($n, $ns)[self::q]",
    "($n, $ns)[b]",
    "($n, $ns)[@x][1]",
    "($n, $ns)[not(@x)][last()]",
    "$ns[text()]",
    "$ns[2]",
    "$ns[3]",
    "$ns[not(text())]",
    "$ns[last()]/text()",
    "$g[2]",
    "$g[. gt 1]",
    "$g[last()]",
    "$g[. gt 1][1]",
    "$gn/s[2]",
    "($m, $s)[. instance of xs:string]",
    "local:many($m)[4]",
    "local:many($m)[position() le 2]",
    "local:many($m)[last()]",
    "local:many($m)[. gt 2]",
    "(for $i in $m return $i * 2)[2]",
    "($m ! (. + 1))[last()]",
    "($m ! (. + 1))[. gt 2][1]",
    "<e>{$m[2]}</e>",
    "<e>{$ns[2]}</e>",
    "<e>{$ns[text()]}{$m[. gt 2]}</e>",
    "if ($m[. gt 2]) then 1 else 2",
    "if ($m[. gt 3]) then 1 else 2",
    "$m[. gt 5] = 1",
    "$m[2] + 1",
    "count($m[. ge 2])",
    "string-join($m[. ge 2] ! string(), '-')",
    "some $x in $m[. gt 1] satisfies $x = 3",
    "try { $m[. gt 1] } catch * { 0 }",
    "let $v := $m[. gt 1] return $v[2]",
    "for $x in $m[position() gt 1] return $m[$x]",
    "for $x at $i in $m return $m[$i][. gt 1]",
    "$m ! $m[position() = last()]",
    "$m ! (., 4)[last()]",
    "$m ! (., 4)[. gt 2][1]",
    "map { 'k': $m[. gt 1] }?k",
    "typeswitch ($m[2]) case xs:integer return $ns[2] default return ()",
    "local:many($m[last()])",
    // A parsed tree finds the descendants of a kind or a name itself.
    "$gp ! descendant::s",
    "$gp ! descendant::s[2]",
    "$gp ! descendant::s[. = 2]",
    "$gp ! descendant::s[last()]",
    "$gp ! descendant::s[position() le 2]",
    "$gp ! descendant::s[..[self::t]]",
    "$gp ! descendant-or-self::*",
    "$gp ! descendant-or-self::*[1]",
    "$gp ! descendant-or-self::*[last()][1]",
    "$gp ! descendant::text()",
    "$gp ! descendant::text()[2]",
    "$gp ! descendant::node()",
    "$gp ! descendant::nope",
    "$gp ! descendant::nope[1]",
    "$gp ! r ! descendant::s[3]",
    "$gp ! r ! t ! descendant-or-self::*",
    "$gp//s",
    "$gp//s[1]",
    "$gp//t/s",
    "$gp/r/descendant::s[last()]",
    "$gp/r/@y",
    "if ($gp ! descendant::t) then 1 else 2",
    "if ($gp ! descendant::nope) then 1 else 2",
    "if ($gp ! descendant::s[4]) then 1 else 2",
    "<e>{$gp ! descendant::s}</e>",
    "<e>{$gp ! descendant::s[2]}</e>",
    "$gp ! descendant::s ! ancestor::*[1]",
    "$gp ! descendant::s[1] ! following::s",
    "$gp ! descendant::t ! s ! preceding::s[1]",
    "($gp ! descendant::s)[2]",
    "$gp ! (descendant::s = 3)",
    "$gp ! descendant::s ! (. + 1)",
    "for $x in $gp ! descendant::s return $x ! ..[self::r]",
    // The focus is put back after a predicate, a step and a path, also
    // when they fail.
    "$n ! (b[. = 2], name(.))",
    "$n ! (b[last()], name(.))",
    "$n ! (b[local:one(0)], name(.), position())",
    "$n ! (b/text(), name(.))",
    "$n ! (b[2]/.., name(.))",
    "$n ! ($m[. gt 1], name(.))",
    "$n ! ($m[last()], name(.))",
    "$n ! (b ! text() ! ancestor::*[1], name(.))",
    "$n ! (b ! text() ! ancestor::*[@x][last()], name(.))",
    "$n ! (try { b[error()] } catch * { name(.) })",
    "$n ! (try { b[local:fails(2)] } catch * { name(.), position() })",
    "$n ! (try { b[last() + 'x'] } catch * { name(.) })",
    "$n ! (try { b ! text() ! ancestor::*[error()] } catch * { name(.) })",
    "$n ! (try { b/error() } catch * { name(.) })",
    "$n ! (try { b/(1, .) } catch * { name(.) })",
    "$n ! (try { $m[error()] } catch * { name(.) })",
    "$n ! (try { $m[last() + 'x'] } catch * { name(.) })",
    "$n ! b ! (try { ..[error()] } catch * { name(.) })",
    // Paths.
    "$n/b",
    "$n/@x",
    "$n/nope",
    "$e/b",
    "$n/b/text()",
    "$n/b/..",
    "$n/b/../b",
    "$n/b/../@x",
    "$n//text()",
    "$n//b",
    "$n/descendant-or-self::node()/b",
    "$n/*/..",
    "$n/./b",
    "$n/b/.",
    "$n/b/string()",
    "$n/b/(. + 1)",
    "$n/(b, @x)",
    "$n/(@x, b, @x)",
    "($n, $ns)/self::*",
    "($ns, $n)/self::*",
    "$ns/self::q/text()",
    "$n/b/ancestor::*",
    "$n/b/preceding-sibling::b",
    "$n/b/following-sibling::b/preceding-sibling::b",
    "reverse($n/b)/..",
    "reverse($n/b)/.",
    "($n/b, $n)/.",
    "$n/b[1]",
    "$n/b[2]/text()",
    "$n/b[. = 2]",
    "$n/b[. = 2]/..",
    "$n/b[last()]",
    "$n/b/last()",
    "$n/b/position()",
    "$n/b/(position() = last())",
    "$n/b[position() lt last()]/text()",
    "($n/b)[2]",
    "$n ! (./b)",
    "$n ! (b/text())",
    "$n ! (./b/..)",
    "$n ! b ! (../@x)",
    "$n ! (b/../b)",
    "$n/b/local:item(.)/@n",
    "$n/b/local:one(1)",
    "$gn/s",
    "$gn/s/following-sibling::t",
    "$gn/s/..",
    "$n/b/$gn/s",
    "count($n//b)",
    "exists($n/b)",
    "empty($n/nope)",
    "$n/b = 2",
    "2 = $n/b",
    "$n/b = $n/b",
    "$n/@x + 1",
    "$n/@x eq '1'",
    "if ($n/b) then 1 else 2",
    "if ($n/nope) then 1 else 2",
    "<e>{$n/b}</e>",
    "<e>{$n/@x}{$n/b/text()}</e>",
    "$n/b ! string()",
    "for $c in $n/b return $c/..",
    "for $c in $n/b return $c/../@x",
    "let $p := $n/b/.. return $p/b",
    "some $c in $n/b satisfies $c/.. is $n",
    "$n/b/(.., .)",
    "typeswitch ($n/b) case element()+ return $n/@x default return ()",
    "try { $n/b/(. + 'x') } catch * { $n/b/text() }",
    "map { 'k': $n/b/text() }?k",
    "local:many($n/b/..)",
    "string-join($n/b/text(), '-')",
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
    "try { error() } catch err:XPTY0004 { 1 }",
    "try { $s + 1 } catch * { error(xs:QName('local:again')) }",
    "try { $m ! (10 idiv (. - 2)) } catch * { $m + 1 }",
    "try { $o } catch * { 1 }, error()",
    "try { error(xs:QName('local:x')) } catch local:y { 1 } catch err:* { 2 }",
    "typeswitch ($s + 1) case xs:integer return 1 default return 2",
    "typeswitch ($o) case xs:integer return error() default return 2",
    "typeswitch ($s) case xs:integer return 1 default $d return $d + 1",
    "<e>{typeswitch ($n) case $a as element(a) return ($a/@x, $a/@x) default return ()}</e>",
    "some $x in $m satisfies $x + $s",
    "every $x as xs:string in $m satisfies true()",
    "some $x in ($m, error()) satisfies $x = 9",
    "some $x in $m satisfies ($x, $x)",
    "every $x in $m satisfies local:fails($x)",
    "map { $m: 1 }",
    "map { $e: 1 }",
    "map { $s: 1, 'abc': 2 }",
    "map { 'a': error() }",
    "map { error(): 1 }",
    "map { $n: 1, '12': 2 }",
    "document { $n/@x }",
    "document { error() }",
    "<e>{document { $n/@x }}</e>",
    "<e>{document { <a/>, error() }}</e>",
    "<e>{document { map { 1: 1 } }}</e>",
    "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { $s + 1 }",
    "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { error() }",
    "<e>{(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { $n/@x, $n/@x }}</e>",
    // A global variable whose value is an error, the first time and
    // again.
    "$gbad",
    "($o, $gbad)",
    "try { $gbad } catch * { $gbad }",
    "$g + 1",
    // An axis step without a context item, and from one that is no node.
    "@x",
    "child::b",
    "..",
    "ancestor::a",
    "$m ! @x",
    "$s ! child::a",
    "$o ! ..",
    "$m ! ancestor::node()",
    "$n ! (b + 1)",
    "<e>{$n ! b}{$n ! @x}</e>",
    // A predicate that fails, one whose value has no truth, and the
    // items before it that are still computed.
    "$n ! b[error()]",
    "$n ! b[local:many(1)]",
    "$n ! b[$m]",
    "$n ! b[(1, 2)]",
    "$n ! b[('a', 'b')]",
    "$n ! b[(1, error())]",
    "$n ! b[map {}]",
    "$n ! b[. + 'x']",
    "$n ! b[local:fails(2)]",
    "$n ! b[local:fails(.)]",
    "$n ! b[local:fails(.)][2]",
    "$n ! b[last() + 'x']",
    "$n ! b[xs:integer('x')]",
    "$n ! b[2][error()]",
    "$n ! b[error()][1]",
    "$n ! b[position() le 1][error()]",
    "$n ! b ! text() ! ancestor::*[error()]",
    "$n ! b ! text() ! ancestor::*[local:fails(2)][1]",
    "$n ! b ! text() ! ancestor::*[1][local:fails(2)]",
    "$n ! b ! text() ! ancestor::*[last()][local:fails(2)]",
    // The position of a filter of a variable is computed once, whatever
    // the variable holds, and so is the other side of a comparison.
    "$m[$o idiv 0]",
    "$m[local:fails(2)]",
    "$m[. = ($o idiv 0)]",
    "$n/b[. = local:fails(2)]",
    "($m[. = 2])[local:fails(2)]",
    "$n ! b ! text() ! ancestor::*[(1, 2)]",
    "$n ! descendant::b[local:fails(2)]",
    "$n ! (b[error()] = 1)",
    "$n ! (if (b[error()]) then 1 else 2)",
    "<e>{$n ! b[error()]}</e>",
    "@x[1]",
    "b[. = 1]",
    "ancestor::*[1]",
    "$m ! b[1]",
    "$o ! ancestor::*[1]",
    "$s ! @x[last()]",
    "$m[error()]",
    "$m[local:fails(.)]",
    "$m[local:fails(.)][2]",
    "$m[local:fails(.)][last()]",
    "$m[(1, 2)]",
    "$m[('a', 'b')]",
    "$m[(1, error())]",
    "$m[. + 'x']",
    "$m[map {}]",
    "$m[[1]]",
    "$m[$gbad]",
    "$m[xs:integer('x')]",
    "$m[. gt 1][error()]",
    "$m[last()][error()]",
    "$m[error()][last()]",
    "$m[2][error()]",
    "(1, 2, error())[3]",
    "(1, 2, error())[last()]",
    "(1, 2, error())[position() le 3]",
    "(1, 2, error())[. gt 0]",
    "(1, 'a')[. gt 0]",
    "($n, 1)[b]",
    "$ns[. + 1]",
    "<e>{$m[. gt 1]}{$n/@x}</e>",
    "if ($m[error()]) then 1 else 2",
    "$m[error()] = 1",
    "local:many($m[error()])",
    "$gp ! descendant::s[error()]",
    "$gp ! descendant::s[local:fails(.)]",
    "$gp ! descendant::s[(1, 2)]",
    "$gp ! descendant::s + 1",
    // Paths from what is no node, and with a step that gives both nodes
    // and other items, as the last step and before another.
    "$m/b",
    "$s/x",
    "$o/..",
    "($n, 1)/b",
    "(1, $n)/b",
    "$n/b/(1, .)",
    "$n/b/(., 1)",
    "$n/b/(1, .)/x",
    "$n/b/(if (. = 2) then 1 else .)",
    "$n/b/(if (. = 2) then 1 else .)/text()",
    "$n/(b + 1)",
    "$n/b/error()",
    "$n/b/$gbad",
    "$n/b + 1",
    "<e>{$n/b}{$n/@x}</e>",
    "$n/b/1/x",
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
    // The body and the handler of a `try`, and what follows one.
    "try { {V} } catch * { 'caught', $err:code }",
    "try { error(xs:QName('local:raised')) } catch * { {V} }",
    "try { {V} } catch err:XPTY0004 { 'type' }",
    "(try { {V} } catch * { 0 }, $o, $m)",
    "<r>{try { {V} } catch * { <caught/> }}</r>",
    // The operand and the results of a `typeswitch`.
    "typeswitch (({V})) case xs:integer return 'i' case element() return 'e' case empty-sequence() return 'none' default $d return count($d)",
    "typeswitch (({V})) case element(a) return 'a' case element(e) return 'e' case element(i) return 'i' default return 'd'",
    "typeswitch ($o) case $v as xs:integer return ({V}) default return ()",
    "typeswitch ($s) case xs:integer return 0 default $d return ($d, {V})",
    "<r>{typeswitch ($o) case xs:integer return ({V}) default return ()}</r>",
    // What a quantifier ranges over, and its condition.
    "some $v in ({V}) satisfies $v = 2",
    "every $v in ({V}) satisfies string($v) != ''",
    "some $v in $m satisfies ({V})",
    // A key and a value of a map.
    "map { 'k': ({V}) }?k",
    "map { ({V}): 1 }?*",
    "count(map { 1: ({V}), 2: ({V}) }?*)",
    // The content of a document node, alone and in an element.
    "<r>{document { {V} }}</r>",
    "document { <s>{{V}}</s> }/s/node()",
    // Under a default collation of its own.
    "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { {V} }",
    "<r>{(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive #) { {V} }}</r>",
];

/// The code of an error raised as `local:{name}`, as a host reads it.
fn local(name: &str) -> String {
    format!("Q{{http://www.w3.org/2005/xquery-local-functions}}{name}")
}

fn framed(body: &str) -> String {
    FRAME.replace("{D}", CALLED).replace("{B}", body)
}

/// [`framed`], with the call as the second item of the query's result.
/// A call that is the whole body of the query runs before the host
/// starts to collect the result, and a query stopped by then is reported
/// at the place of its body; an item of a sequence is computed when the
/// host asks for it, so an error of a stopped query keeps its own place.
fn framed_late(body: &str) -> String {
    framed(body).replace("; local:f((), 5,", "; 0, local:f((), 5,")
}

/// A query whose own body is `{B}`, with the variables of [`FRAME`] bound
/// by `let`. `{D}` is for declarations before it.
const MAIN: &str = "declare namespace p = 'urn:p'; \
     {D} \
     let $e := () let $o := 5 let $m := (1, 2, 3) let $s := 'abc' \
     let $n := <a x='1'><b>1</b><b>2</b></a> let $ns := (<p/>, <q>t</q>) \
     return ({B})";

/// `body` as the body of the query itself: the host collects what its
/// outermost step hands on.
fn mained(body: &str) -> String {
    MAIN.replace("{D}", CALLED).replace("{B}", body)
}

/// Every third of [`PLACES`], from the `turn`-th on: the places a case is
/// put in as the body of the query, which differs from the body of a
/// function only in who takes what its outermost step hands on. The
/// cases take turns, so every place has every kind of case.
fn main_places(turn: usize) -> impl Iterator<Item = &'static &'static str> {
    PLACES.iter().skip(turn % 3).step_by(3)
}

/// The cases with their numbers, for [`main_places`].
fn numbered<T>(cases: &[T]) -> Vec<(usize, &T)> {
    cases.iter().enumerate().collect()
}

/// Runs `each` for every one of `cases`, on as many threads as the
/// machine has cores: the cases are many and do not depend on one
/// another. A case that panics fails the test.
fn for_all<T: Sync>(cases: &[T], each: impl Fn(&T) + Sync) {
    let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads.min(8) {
            scope.spawn(|| {
                while let Some(case) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                    each(case);
                }
            });
        }
    });
}

/// Every eighth of [`VALUES`], from the `part`-th on, in every place.
/// The eight parts are tests of their own, which the runner starts side
/// by side: each query runs five times (`both_ways`), and all the values
/// in one test took more than a minute beside the other tests.
fn every_step_gives_its_value_in_every_place(part: usize) {
    let values: Vec<_> = numbered(VALUES)
        .into_iter()
        .filter(|(turn, _)| turn % 8 == part)
        .collect();
    for_all(&values, |(turn, v)| {
        for place in PLACES {
            // The outcome may be an error, such as the effective boolean
            // value of three numbers: the same one both ways.
            let _ = both(&framed(&place.replace("{V}", v)));
        }
        for place in main_places(*turn) {
            let _ = both(&mained(&place.replace("{V}", v)));
        }
    });
}

#[test]
fn every_step_gives_its_value_in_every_place_1_of_8() {
    every_step_gives_its_value_in_every_place(0);
}

#[test]
fn every_step_gives_its_value_in_every_place_2_of_8() {
    every_step_gives_its_value_in_every_place(1);
}

#[test]
fn every_step_gives_its_value_in_every_place_3_of_8() {
    every_step_gives_its_value_in_every_place(2);
}

#[test]
fn every_step_gives_its_value_in_every_place_4_of_8() {
    every_step_gives_its_value_in_every_place(3);
}

#[test]
fn every_step_gives_its_value_in_every_place_5_of_8() {
    every_step_gives_its_value_in_every_place(4);
}

#[test]
fn every_step_gives_its_value_in_every_place_6_of_8() {
    every_step_gives_its_value_in_every_place(5);
}

#[test]
fn every_step_gives_its_value_in_every_place_7_of_8() {
    every_step_gives_its_value_in_every_place(6);
}

#[test]
fn every_step_gives_its_value_in_every_place_8_of_8() {
    every_step_gives_its_value_in_every_place(7);
}

#[test]
fn every_error_is_the_one_it_was_in_every_place() {
    for_all(&numbered(ERRORS), |(turn, e)| {
        for place in PLACES {
            let _ = both(&framed(&place.replace("{V}", e)));
        }
        for place in main_places(*turn) {
            let _ = both(&mained(&place.replace("{V}", e)));
        }
        // And it is an error where the whole value is wanted.
        assert!(both(&framed(e)).is_err(), "{e}");
        assert!(both(&mained(e)).is_err(), "{e}");
    });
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
        ("try { $m } catch * { $s }", "1\n2\n3"),
        (
            "try { $m ! (10 idiv (. - 2)) } catch err:FOAR0001 { 'zero' } catch * { 'other' }",
            "\"zero\"",
        ),
        (
            "try { error(xs:QName('local:x'), 'msg', $m) } catch local:x { $err:value, $err:description }",
            "1\n2\n3\n\"msg\"",
        ),
        (
            "for $x in $m return try { 10 idiv ($x - 2) } catch * { $x }",
            "-10\n2\n10",
        ),
        (
            "$m ! (try { 10 idiv (. - 2) } catch * { . }, .)",
            "-10\n1\n2\n2\n10\n3",
        ),
        (
            "(try { local:one(local:fails(2)) } catch * { $o }) + local:one($o)",
            "11",
        ),
        (
            "<e>{try { $m, error() } catch * { <c/>, $o }}</e>",
            "<e><c/>5</e>",
        ),
        (
            "($ns, $n, $o, $n/b) ! (typeswitch (.) case element(p) return 'p' \
             case element(b) return 'b' case $x as element() return name($x) \
             default return 'd')",
            "\"p\"\n\"q\"\n\"a\"\n\"d\"\n\"b\"\n\"b\"",
        ),
        (
            "typeswitch ($ns) case $v as element()+ return count($v) default $d return count($d)",
            "2",
        ),
        (
            "typeswitch ($s) case xs:integer return 'i' default $d return ($d, $d)",
            "\"abc\"\n\"abc\"",
        ),
        (
            "<e>{typeswitch ($o) case $v as xs:integer return attribute a { $v } \
             default return ()}</e>",
            "<e a=\"5\"/>",
        ),
        ("every $x in $m satisfies $x lt $o", "true()"),
        ("some $x in $m, $y in $m satisfies $x + $y = 6", "true()"),
        (
            "every $x in $m, $y in ($x, $o) satisfies $y ge $x",
            "true()",
        ),
        ("some $x in $e satisfies error()", "false()"),
        ("every $x in $e satisfies error()", "true()"),
        (
            "$m ! (some $x in $m satisfies $x gt .)",
            "true()\ntrue()\nfalse()",
        ),
        ("map { 'a': map { 'b': $m } }?a?b", "1\n2\n3"),
        ("map:size(map { 1: $e, 2: $m })", "2"),
        (
            "map { local:one($o): local:many($m) }?6",
            "1\n2\n3\n1\n2\n3",
        ),
        ("map { $n/b[1]: 1 }?*", "1"),
        ("document { $ns, $s }", "<p/><q>t</q>abc"),
        (
            "<e>{document { <a/>, $s, <b>{$o}</b> }}</e>",
            "<e><a/>abc<b>5</b></e>",
        ),
        ("<e>{$o, document { $s }, $o}</e>", "<e>5abc5</e>"),
        ("<e>{document { document { <a/> } }}</e>", "<e><a/></e>"),
        (
            "<e>{attribute a { 1 }, document { 'x' }}</e>",
            "<e a=\"1\">x</e>",
        ),
        ("count(document { $e }/node())", "0"),
        // After a document node the open element takes attributes again.
        (
            "<e>{document { () }, attribute a { 1 }}</e>",
            "<e a=\"1\"/>",
        ),
        (
            "<e>{if ($o) then (document { () }, attribute a { 1 }) else ()}</e>",
            "<e a=\"1\"/>",
        ),
        (
            "let $d := document { <r>{$m ! <i>{.}</i>}</r> } return $d/r/i[last()]",
            "<i>3</i>",
        ),
        // A shallow copy, as an XSLT host makes it, has the base URI of
        // its original.
        (
            "let $b := <a xml:base='http://example.org/x/'><b/></a>/b \
             let $c := (# urdr:copy-base-uri #) { ($b, element c { <d/> }) } \
             return string(base-uri($c))",
            "\"http://example.org/x/\"",
        ),
        // So has a document node made for one, alone and among the
        // content of an element (where it gives its children, which
        // have the base of the element then).
        (
            "let $b := <a xml:base='http://example.org/x/'><b/></a>/b \
             let $c := (# urdr:copy-base-uri #) { ($b, document { <d/> }) } \
             return (string(base-uri($c)), string(base-uri($c/d)))",
            "\"http://example.org/x/\"\n\"http://example.org/x/\"",
        ),
        (
            "let $b := <a xml:base='http://example.org/x/'><b/></a>/b \
             let $e := <e xml:base='http://example.org/y/'>{ \
               (# urdr:copy-base-uri #) { ($b, document { <d/> }) } }</e> \
             return string(base-uri($e/d))",
            "\"http://example.org/y/\"",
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
        ("try { error() } catch err:XPTY0004 { 1 }", "err:FOER0000"),
        ("try { local:fails(2) } catch err:* { 1 }", two.as_str()),
        ("try { $s + 1 } catch * { $m + 1 }", "err:XPTY0004"),
        (
            "typeswitch ($s) case xs:integer return 1 default $d return $d + 1",
            "err:XPTY0004",
        ),
        (
            "every $x as xs:string in $m satisfies true()",
            "err:XPTY0004",
        ),
        ("some $x in $m satisfies ($x, $x)", "err:FORG0006"),
        ("map { $m: 1 }", "err:XPTY0004"),
        ("map { $s: 1, 'abc': 2 }", "err:XQDY0137"),
        ("map { $n: 1, '12': 2 }", "err:XQDY0137"),
        ("document { $n/@x }", "err:XPTY0004"),
        ("<e>{document { $n/@x }}</e>", "err:XPTY0004"),
        ("<e>{'x', document { 'y' }, $n/@x}</e>", "err:XQTY0024"),
        (
            "<e>{typeswitch ($n) case $a as element(a) return (<w>{$a/b}</w>, $a/@x) \
             default return ()}</e>",
            "err:XQTY0024",
        ),
    ] {
        assert_eq!(error(&framed(body)), code, "{body}");
    }
    // A default collation of its own, which the functions it calls do
    // not have, and which whoever takes its items does not have either.
    for (body, expected) in [
        (
            "{ $s = 'ABC', $s eq 'ABC', compare($s, 'ABC') }",
            "true()\ntrue()\n0",
        ),
        (
            "{ $m ! ($s = 'ABC') }, $s = 'ABC'",
            "true()\ntrue()\ntrue()\nfalse()",
        ),
        ("{ local:same($s), $s = 'ABC' }", "false()\ntrue()"),
        ("{ some $x in ('X', 'ABC') satisfies $x = $s }", "true()"),
        ("{ try { error() } catch * { $s = 'ABC' } }", "true()"),
        ("{ distinct-values(($s, 'ABC', 'x')) }", "\"abc\"\n\"x\""),
    ] {
        let body = format!("(# urdr:default-collation {CASELESS} #) {body}");
        assert_eq!(value(&framed(&body)), expected, "{body}");
    }
    assert_eq!(
        value(&framed(&format!(
            "for $x in (# urdr:default-collation {CASELESS} #) {{ ($s, 'ABC') }} return $x = 'abc'"
        ))),
        "true()\nfalse()"
    );
    assert_eq!(
        value(&framed(&format!(
            "<e>{{(# urdr:default-collation {CASELESS} #) {{ \
             if ($s = 'ABC') then <same/> else <other/> }}}}</e>"
        ))),
        "<e><same/></e>"
    );
    assert_eq!(
        value(&framed(&format!(
            "<e>{{(# urdr:default-collation {CASELESS} #) {{ <a/> }}, $s = 'ABC'}}</e>"
        ))),
        "<e><a/>false</e>"
    );
    assert_eq!(
        value(&framed(&format!(
            "<e>{{((# urdr:default-collation {CASELESS} #) {{ <a/>, <b/> }}) ! \
             (if ($s = 'ABC') then <same/> else <other/>)}}</e>"
        ))),
        "<e><other/><other/></e>"
    );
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
        ("every $x in ($m, error()) satisfies $x gt 1", "false()"),
        (
            "some $x in $m, $y in ($x, error()) satisfies $y = 1",
            "true()",
        ),
        (
            "some $x in $m satisfies (if ($x = 2) then true() else if ($x = 3) then error() else false())",
            "true()",
        ),
        // The result of a case is read as far as it is needed; the body
        // of a `try` runs whole.
        (
            "(typeswitch ($o) case xs:integer return ($m, error()) default return ()) = 1",
            "true()",
        ),
        ("(try { $m, error() } catch * { 0 }) = 1", "false()"),
        ("exists(try { ($o, error()) } catch * { () })", "false()"),
        ("(try { error() } catch * { ($m, error()) }) = 1", "true()"),
        (
            "typeswitch ($o) case xs:string return error() default return 'd'",
            "\"d\"",
        ),
        ("exists(document { $m })", "true()"),
        (
            "head((# urdr:default-collation {C} #) { ($m, error()) })",
            "1",
        ),
        ("map { 'a': $o }?b", ""),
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
        let body = &body.replace("{C}", CASELESS);
        // As the body of a function and as the body of the query.
        for q in [framed(body), mained(body)] {
            match both(&q) {
                Ok(v) => assert_eq!(v, expected, "{q}"),
                Err(_) => assert_eq!("err", expected, "{q}"),
            }
        }
    }
}

#[test]
fn the_first_error_is_the_one_raised() {
    let code = |body: &str| {
        let code = error(&framed(body));
        // The body of the query raises the one the body of a function
        // does.
        assert_eq!(error(&mained(body)), code, "{body}");
        code
    };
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
        // A key before its value, an entry before the next, the check
        // of a key before the value is computed.
        (
            "map { error(xs:QName('local:a')): error(xs:QName('local:b')) }",
            "a",
        ),
        (
            "map { 'k': error(xs:QName('local:a')), error(xs:QName('local:b')): 1 }",
            "a",
        ),
        (
            "map { 'k': 1, 'k': error(xs:QName('local:a')) }",
            "err:XQDY0137",
        ),
        ("map { $m: error(xs:QName('local:a')) }", "err:XPTY0004"),
        // The operand before a result, the body before a handler, a
        // sequence before the condition.
        (
            "typeswitch (error(xs:QName('local:a'))) case xs:integer return \
             error(xs:QName('local:b')) default return 1",
            "a",
        ),
        (
            "try { error(xs:QName('local:a')) } catch * { error(xs:QName('local:b')) }",
            "b",
        ),
        (
            "try { error(xs:QName('local:a')) } catch local:b { 1 }",
            "a",
        ),
        (
            "some $x in error(xs:QName('local:a')) satisfies error(xs:QName('local:b'))",
            "a",
        ),
        (
            "some $x in (1, error(xs:QName('local:a'))) satisfies error(xs:QName('local:b'))",
            "b",
        ),
        (
            "some $x as xs:string in ($o, error(xs:QName('local:a'))) satisfies true()",
            "err:XPTY0004",
        ),
        ("document { error(xs:QName('local:a')), $n/@x }", "a"),
        (
            "document { $n/@x, error(xs:QName('local:a')) }",
            "err:XPTY0004",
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
    // The steps a module's code has under its own default collation.
    "try { $m + 1 } catch * { $err:code, $err:module, $s = 'ABC' }",
    "try { m:fails(2) } catch err:NONE { 0 }",
    "try { m:fails(2) } catch * { error($err:code, 'again') }",
    "typeswitch ($n) case element(a) return m:item($s) default return ()",
    "typeswitch ($s) case $v as xs:string return $v = 'ABC' default return ()",
    "some $x in $m satisfies $s = 'ABC'",
    "every $x in $m satisfies m:fails($x)",
    "map { $s: $s = 'ABC' }?*",
    "document { m:items($m) }",
    "document { $n/@x }",
    "<e>{document { m:items($m), $s = 'ABC' }}</e>",
    "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/codepoint #) \
     { $s = 'ABC', m:items($o) }",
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

/// A context whose query may hold `bytes` of memory.
fn limited_to(bytes: usize) -> DynamicContext {
    DynamicContext {
        interrupt: Interrupt::with_memory_limit(None, None, Some(bytes)),
        ..DynamicContext::default()
    }
}

// The three tests that follow were one. Each query of theirs runs five
// times (`both_ways`), and together they took more than a minute, so
// each part is a test of its own that the runner starts beside the
// others.

#[test]
fn a_value_over_the_memory_limit_is_refused_where_it_was() {
    let limited = || limited_to(1 << 20);
    // A limit of 128 KiB for the values that are put in every place, so
    // that the many queries of this test stay short: each value is twice
    // the limit or more, as 2 MB were of a limit of 1 MiB.
    let tight = || limited_to(1 << 17);
    // A quarter of a megabyte of text, and five thousand elements.
    const LARGE: &[&str] = &[
        "string-join((1 to 25000) ! 'xxxxxxxxxx')",
        "(1 to 5000) ! <i>{.}</i>",
        "for $i in 1 to 25000 return 'xxxxxxxxxx'",
        "let $x := (1 to 25000) ! 'xxxxxxxxxx' return count($x)",
        "local:many((1 to 12500) ! 'xxxxxxxxxx')",
        "try { (1 to 25000) ! 'xxxxxxxxxx' } catch * { 0 }",
        "try { error() } catch * { (1 to 25000) ! 'xxxxxxxxxx' }",
        "typeswitch ($o) case xs:integer return (1 to 25000) ! 'xxxxxxxxxx' default return ()",
        "typeswitch ((1 to 25000) ! 'xxxxxxxxxx') case xs:string+ return 1 default return ()",
        "typeswitch ((1 to 25000) ! 'xxxxxxxxxx') case $v as xs:string+ return $v default return ()",
        "map { 'k': (1 to 25000) ! 'xxxxxxxxxx' }?k",
        "map { (1 to 25000) ! 'xxxxxxxxxx': 1 }?*",
        // Without a lookup around it, which has no step, the map is one.
        "map:size(map { (1 to 25000) ! 'xxxxxxxxxx': 1 })",
        "map:size(map { 'k': (1 to 25000) ! 'xxxxxxxxxx' })",
        "$gbig",
        "($o, $gbig)",
        "((1 to 25000) ! 'xxxxxxxxxx')[. ne '']",
        "((1 to 25000) ! 'xxxxxxxxxx')[last()]",
        "((1 to 25000) ! 'xxxxxxxxxx')[position() gt 1]",
        "((1 to 25000) ! 'xxxxxxxxxx')[position() le 18750]",
        "((1 to 25000) ! 'xxxxxxxxxx')[. ne ''][last()]",
        "$gbig[position() gt 1][last()]",
        "$n/b/((1 to 12500) ! 'xxxxxxxxxx')",
        "$n/((1 to 5000) ! <i>{.}</i>)/self::i",
        "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/codepoint #) \
         { (1 to 25000) ! 'xxxxxxxxxx' }",
    ];
    let refused_at = std::sync::Mutex::new(std::collections::BTreeSet::new());
    let main_refused_at = std::sync::Mutex::new(std::collections::BTreeSet::new());
    for_all(&numbered(LARGE), |(turn, large)| {
        for place in PLACES {
            let q = framed_late(&place.replace("{V}", large));
            if let Err(e) = both_with(&q, &NO_LIBRARIES, tight) {
                refused_at
                    .lock()
                    .unwrap()
                    .insert((e.span.start, e.span.end));
            }
        }
        // And as the body of the query, whose items the host counts.
        for place in main_places(*turn) {
            let q = mained(&place.replace("{V}", large));
            if let Err(e) = both_with(&q, &NO_LIBRARIES, tight) {
                main_refused_at
                    .lock()
                    .unwrap()
                    .insert((e.span.start, e.span.end));
            }
        }
        // Refused where the whole value is wanted.
        let whole = both_with(
            &framed_late(&format!("let $v := ({large}) return count($v)")),
            &NO_LIBRARIES,
            tight,
        );
        assert_eq!(
            whole.unwrap_err().prefixed_code(),
            "urdr:LIMT0001",
            "{large}"
        );
    });
    // The refusals are told apart by their places: they are not all at
    // the place of the query's body.
    let refused_at = refused_at.into_inner().unwrap();
    assert!(refused_at.len() > 20, "{refused_at:?}");
    let main_refused_at = main_refused_at.into_inner().unwrap();
    assert!(main_refused_at.len() > 20, "{main_refused_at:?}");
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
}

#[test]
fn many_nodes_over_the_memory_limit_are_refused_where_they_were() {
    // Nodes count by their handles alone, since their tree is counted
    // once, while it lives: `$gmany` is an element with 512 children in
    // a parsed tree of about 32 KB, whose handles are 20 KB more, over a
    // limit of 48 KiB. (An element built by a constructor in the query
    // counts its content as it is built, and is refused before any step
    // reads it.)
    let fewer = || limited_to(48 << 10);
    const MANY: &[&str] = &[
        "$gmany ! i",
        "$gmany ! child::node()",
        "$gmany/i",
        "$gmany/i/self::i",
        "$gmany/i/string()",
        "$gmany/i/..",
        "$gmany/i[1]/following-sibling::i/self::i",
        "$gmany ! *[1] ! following-sibling::i",
        "$gmany ! *[512] ! preceding-sibling::i",
        "$gmany ! *[512] ! preceding-sibling::i[. eq '']",
        "$gmany ! *[512] ! preceding-sibling::i[position() gt 1]",
        "$gmany ! *[512] ! preceding-sibling::i[last()]",
        "$gmany ! *[512] ! preceding-sibling::i[position() lt last()]",
        // A path from the context item or the root is not collected.
        "$gmany ! ./i",
        "$gmany ! ./i[. eq '']",
        "$gmany ! ./i[last()]",
        "$gmany ! /descendant::i",
        "$gmany ! (./i ! 1)",
        "$gmany ! *[512] ! preceding-sibling::i[. eq ''][last()]",
        "$gmany ! *[512] ! preceding::i",
        "$gmany ! i[. eq '']",
        "$gmany ! i[position() gt 1]",
        "$gmany ! i[last()]",
        "$gmany ! i[position() gt 1][last()]",
        "$gmany ! i[last() - 1][. eq '']",
        "$gmany ! descendant::i",
        "$gmany ! descendant::i[. eq '']",
        "$gmany ! descendant::i[last()]",
        "$gmany ! descendant-or-self::node()[self::i]",
        "$gmany/i[. eq '']",
        "$gmany/i[last()]/preceding-sibling::i",
        "($gmany ! i)[. eq '']",
        "($gmany ! i)[position() gt 1]",
        "($gmany ! i)[last()]",
        "($gmany ! i)[. eq ''][last()]",
    ];
    let nodes_refused_at = std::sync::Mutex::new(std::collections::BTreeSet::new());
    let main_refused_at = std::sync::Mutex::new(std::collections::BTreeSet::new());
    for_all(&numbered(MANY), |(turn, many)| {
        for place in PLACES {
            let q = framed_late(&place.replace("{V}", many));
            if let Err(e) = both_with(&q, &NO_LIBRARIES, fewer)
                && e.prefixed_code() == "urdr:LIMT0001"
            {
                let at = (e.span.start, e.span.end);
                nodes_refused_at.lock().unwrap().insert(at);
            }
        }
        for place in main_places(*turn) {
            let q = mained(&place.replace("{V}", many));
            if let Err(e) = both_with(&q, &NO_LIBRARIES, fewer)
                && e.prefixed_code() == "urdr:LIMT0001"
            {
                let at = (e.span.start, e.span.end);
                main_refused_at.lock().unwrap().insert(at);
            }
        }
        let whole = both_with(
            &framed_late(&format!("let $v := ({many}) return count($v)")),
            &NO_LIBRARIES,
            fewer,
        );
        assert_eq!(
            whole.unwrap_err().prefixed_code(),
            "urdr:LIMT0001",
            "{many}"
        );
    });
    let nodes_refused_at = nodes_refused_at.into_inner().unwrap();
    assert!(nodes_refused_at.len() > 20, "{nodes_refused_at:?}");
    // The input of a step that does not read the size is not collected:
    // many nodes that come one at a time and give nothing are not counted.
    for few in ["$gmany ! ./i/self::nope", "$gmany ! ./i/nope"] {
        for place in PLACES {
            let _ = both_with(
                &framed_late(&place.replace("{V}", few)),
                &NO_LIBRARIES,
                fewer,
            );
        }
        let q = framed(&format!("count({few})"));
        assert_eq!(both_with(&q, &NO_LIBRARIES, fewer).unwrap(), "0", "{few}");
    }
    // The tree itself is under that limit.
    assert_eq!(
        both_with(&framed("count($gmany/i[1])"), &NO_LIBRARIES, fewer).unwrap(),
        "1"
    );
    // Where the nodes are the body of the query, the refusals are told
    // apart by their places too.
    let main_refused_at = main_refused_at.into_inner().unwrap();
    assert!(main_refused_at.len() > 20, "{main_refused_at:?}");
}

#[test]
fn a_value_a_call_makes_too_large_is_refused() {
    // A value that a call makes too large out of arguments that are
    // not: 800,000 characters in 200,000 words are under the limit of
    // 1 MiB, and twice the text, or the words as items of their own, are
    // over it.
    let words = "aaa,".repeat(200_000);
    let given = || DynamicContext {
        context_item: Some(Item::Atomic(AtomicValue::string(words.as_str()))),
        ..limited_to(1 << 20)
    };
    const CASES: &[(&str, &str)] = &[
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
        // The limit is not an error a query can catch.
        ("try { concat($h, $h) } catch * { 0 }", "err"),
        ("try { string-length($h) } catch * { 0 }", "800000"),
        (
            "try { error() } catch * { string-join(tokenize($h, ',')) }",
            "err",
        ),
        ("try { error() } catch * { tokenize($h, ',') }", "err"),
        (
            "try { error() } catch * { tokenize($h, ',') ! string() }",
            "err",
        ),
        (
            "some $x in tokenize($h, ',') satisfies $x = 'zzz'",
            "false()",
        ),
        (
            "every $x in tokenize($h, ',') satisfies $x = 'aaa'",
            "false()",
        ),
        (
            "some $x in (let $t := tokenize($h, ',') return $t) satisfies $x = 'zzz'",
            "err",
        ),
        ("map { 'k': tokenize($h, ',') }?k = 'zzz'", "err"),
        ("map { concat($h, $h): 1 }?*", "err"),
        (
            "typeswitch (tokenize($h, ',')) case xs:string+ return 1 default return 2",
            "err",
        ),
        (
            "typeswitch ($h) case $v as xs:string return string-length($v) default return 2",
            "800000",
        ),
        // A predicate whose first item is a node holds, and what comes
        // after the node is not computed.
        (
            "<a><b/></a>/b[(., string-join(tokenize($h, ',')))] ! name()",
            "\"b\"",
        ),
        (
            "<a><b/></a> ! b[(., string-join(tokenize($h, ',')))][1] ! name()",
            "\"b\"",
        ),
        (
            "(<a><b/></a> ! b)[(., string-join(tokenize($h, ',')))] ! name()",
            "\"b\"",
        ),
        ("string-length(document { $h, $h })", "err"),
        ("string-length(document { substring($h, 1, 10) })", "10"),
    ];
    for_all(CASES, |(body, expected)| {
        let q = format!("declare function local:f($h) {{ {body} }}; local:f(.)[1], ()");
        match both_with(&q, &NO_LIBRARIES, given) {
            Ok(v) => assert_eq!(&v, expected, "{body}"),
            Err(e) => {
                assert_eq!(&"err", expected, "{body}: {e:?}");
                assert_eq!(e.prefixed_code(), "urdr:LIMT0001", "{body}");
            }
        }
    });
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
        // The limit is not an error a query can catch.
        "declare function local:f($n) { if ($n = 0) then 0 else \
           try { 1 + local:f($n - 1) } catch * { -1 } }; local:f(N)",
        "declare function local:f($n) { if ($n = 0) then 0 else \
           try { error() } catch * { 1 + local:f($n - 1) } }; local:f(N)",
        "declare function local:f($n) { typeswitch ($n) case xs:integer return \
           if ($n = 0) then 0 else 1 + local:f($n - 1) default return () }; local:f(N)",
        "declare function local:f($n) { typeswitch (if ($n = 0) then () else local:f($n - 1)) \
           case empty-sequence() return 0 default $d return $d + 1 }; local:f(N)",
        "declare function local:f($n) { if ($n = 0) then true() else \
           some $x in (1, 2) satisfies local:f($n - 1) }; local:f(N)",
        "declare function local:f($n) { if ($n = 0) then true() else \
           every $x in local:f($n - 1) satisfies $x }; local:f(N)",
        "declare function local:f($n) { if ($n = 0) then map { } else \
           map { 'k': local:f($n - 1) } }; count(local:f(N))",
        "declare function local:f($n) { document { if ($n = 0) then () else \
           <a>{local:f($n - 1)}</a> } }; count(local:f(N)//a)",
        "declare function local:f($n) { <a>{ if ($n = 0) then () else \
           document { local:f($n - 1) } }</a> }; count(local:f(N)//a)",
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
        // The variables of a case, a handler and a quantifier.
        (
            "for $x in (try { for $y in $m return $y * 10 } catch * { 0 }) return $x + 1",
            "11\n21\n31",
        ),
        (
            "typeswitch ($m) case $v as xs:integer+ return \
             (for $v in $v return $v * 2, count($v)) default return ()",
            "2\n4\n6\n3",
        ),
        (
            "some $x in $m satisfies (some $x in ($x + 1) satisfies $x = 4)",
            "true()",
        ),
        (
            "try { error(xs:QName('local:a'), 'A') } catch * { \
             try { error(xs:QName('local:b'), 'B') } catch * { $err:description }, \
             $err:description }",
            "\"B\"\n\"A\"",
        ),
        (
            "for $x in $m return (typeswitch ($x) case $x as xs:integer return $x * 10 \
             default return (), $x)",
            "10\n1\n20\n2\n30\n3",
        ),
        (
            "for $x in (typeswitch ($m) case $v as xs:integer+ return $v default return ()) \
             return (typeswitch ($x) case $v as xs:integer return $v + 1 default return ())",
            "2\n3\n4",
        ),
        (
            "(some $x in $m satisfies $x = 3, every $x in $m satisfies $x = 3, \
             for $x in $m return $x)",
            "true()\nfalse()\n1\n2\n3",
        ),
        (
            "for $x in $m return (some $y in $m satisfies $y gt $x, $x)",
            "true()\n1\ntrue()\n2\nfalse()\n3",
        ),
        // A function that calls itself has a frame for each call, also
        // after an error was caught inside it.
        ("local:walk(3)", "3\n2\n1\n0\n1\n2\n3"),
        ("local:caught(3)", "3\n2\n1\n\"two\"\n1\n2\n3"),
    ] {
        let q = FRAME
            .replace(
                "{D}",
                "declare function local:walk($n) { \
                   if ($n = 0) then 0 else \
                   let $before := $n return ($before, local:walk($n - 1), $before) }; \
                 declare function local:raises($n) { \
                   if ($n = 0) then error(xs:QName('local:two'), 'two') else \
                   let $before := $n return ($before, local:raises($n - 1)) }; \
                 declare function local:caught($n) { \
                   if ($n = 0) then try { local:raises(4) } catch * { $err:description } else \
                   let $before := $n return ($before, local:caught($n - 1), $before) };",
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
        // The steps that pass the focus on, and a focus that is the one
        // it was after an error was caught under another.
        (
            "$m ! (typeswitch (.) case $v as xs:integer return . + $v default return ())",
            "2\n4\n6",
        ),
        (
            "$ns ! (some $x in $m satisfies name(.) = 'q')",
            "false()\ntrue()",
        ),
        ("$ns ! map { 'n': name(.) }?n", "\"p\"\n\"q\""),
        ("$ns ! document { . }/*/name()", "\"p\"\n\"q\""),
        (
            "$ns ! (try { $m ! (if (. = 2) then error() else .) } catch * { name(.) }, name(.))",
            "\"p\"\n\"p\"\n\"q\"\n\"q\"",
        ),
        (
            "$m ! (try { local:name-of-focus() } catch * { . })",
            "1\n2\n3",
        ),
        (
            "<e>{$ns ! document { <i n='{name(.)}'/>, position() }}</e>",
            "<e><i n=\"p\"/>1<i n=\"q\"/>2</e>",
        ),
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
fn the_axes_from_a_namespace_node_are_those_of_the_old_way() {
    // XQuery has no namespace axis, so a function is given namespace
    // nodes only by a host: here as an external variable, read with
    // XPath. Their tree holds nothing but them, and the axes that leave
    // one go through its element.
    let xpath = StaticContext::new(Language::XPath, Version::V3_1);
    let found = analyze_program(
        "parse-xml('<r xmlns:p=\"urn:p\"><c xmlns:q=\"urn:q\" a=\"1\"><g/></c></r>')/r/c/namespace::*",
        &xpath,
        &NO_LIBRARIES,
    )
    .unwrap();
    let nodes = evaluate_to_sequence(
        &lower_with(&found.main, &LowerOptions::default()).unwrap(),
        &DynamicContext::default(),
    )
    .unwrap();
    assert_eq!(nodes.len(), 3, "p, q and xml");
    let given = || DynamicContext {
        variables: [(
            urdr_xq_plan::VarName {
                namespace: "".into(),
                local: "x".into(),
            },
            nodes.clone(),
        )]
        .into(),
        ..DynamicContext::default()
    };
    for (body, expected) in [
        ("$v ! .. ! name()", "\"c\"\n\"c\"\n\"c\""),
        ("$v ! parent::c ! name()", "\"c\"\n\"c\"\n\"c\""),
        ("$v ! parent::r ! name()", ""),
        (
            "$v ! self::node() ! string()",
            "\"urn:p\"\n\"urn:q\"\n\"http://www.w3.org/XML/1998/namespace\"",
        ),
        ("$v[2] ! ancestor::* ! name()", "\"r\"\n\"c\""),
        ("$v[2] ! ancestor::*[1] ! name()", "\"c\""),
        ("$v[2] ! ancestor::*[last()] ! name()", "\"r\""),
        ("$v[2] ! ancestor::*[g] ! name()", "\"c\""),
        (
            "$v[2] ! ancestor::node()[position() le 2] ! name()",
            "\"r\"\n\"c\"",
        ),
        (
            "$v[2] ! ancestor-or-self::node() ! name()",
            "\"\"\n\"r\"\n\"c\"\n\"q\"",
        ),
        ("$v[2] ! ancestor-or-self::node()[2] ! name()", "\"c\""),
        ("count($v ! child::node())", "0"),
        ("count($v ! attribute::*)", "0"),
        ("count($v ! descendant-or-self::node())", "3"),
        ("$v[1] ! following::node() ! name()", "\"g\""),
        ("$v[2]/.. ! name()", "\"c\""),
        ("$v/.. ! name()", "\"c\""),
        ("$v/ancestor::* ! name()", "\"r\"\n\"c\""),
        ("$v/../@a ! string()", "\"1\""),
        ("$v[2]/..[@a] ! name()", "\"c\""),
        ("$v[self::node()] ! name()", "\"p\"\n\"q\"\n\"xml\""),
        ("$v[..][last()] ! name()", "\"xml\""),
        ("if ($v[1] ! ..) then 'T' else 'F'", "\"T\""),
        ("if ($v[1] ! child::node()) then 'T' else 'F'", "\"F\""),
    ] {
        let q = format!(
            "declare variable $x external; \
             declare function local:f($v) {{ {body} }}; local:f($x)"
        );
        let out = both_with(&q, &NO_LIBRARIES, given).unwrap_or_else(|e| panic!("{body}: {e:?}"));
        assert_eq!(out, expected, "{body}");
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
        // A document node in the content gives its children, which end
        // the attributes; while they are built the rules are not theirs.
        (
            format!(
                "<e>{{{}}}</e>",
                first("attribute a { 1 }, document { <f/> }, attribute b { 2 }")
            ),
            "err:XTDE0410",
        ),
        (
            format!(
                "<e>{{{}}}</e>",
                first(
                    "attribute a { 1 }, attribute a { 2 }, document { <f>{local:attr(1)}</f>, 'x' }"
                )
            ),
            "<e a=\"2\"><f k=\"1\"/>x</e>",
        ),
        (
            format!(
                "<e>{{{}}}</e>",
                first("document { <f/>, attribute a { 1 } }")
            ),
            "err:XPTY0004",
        ),
        (
            format!(
                "<e>{{{}}}</e>",
                first(
                    "typeswitch ($o) case xs:integer return (local:attr(1), local:attr(2)) default return ()"
                )
            ),
            "<e k=\"2\"/>",
        ),
        (
            format!(
                "<e>{{{}}}</e>",
                first("try { local:attr(1), local:attr(2) } catch * { () }")
            ),
            "<e k=\"2\"/>",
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
fn the_body_of_a_query_gives_the_same_whichever_way_the_host_runs_it() {
    // A host that runs a query to its end (`evaluate_to_sequence`,
    // `evaluate_updating`, `evaluate_kept`) has the body run from steps;
    // one that asks for an item at a time, or for a document built of the
    // result, has it run the old way. A query with declarations and one
    // without.
    for (q, expected) in [
        (
            "declare function local:one($x) { $x + 1 }; \
             for $i in 1 to 3 return local:one($i)",
            "2\n3\n4",
        ),
        ("for $i in 1 to 3 return $i + 1", "2\n3\n4"),
        (
            "let $n := <a><b>1</b><b>2</b></a> return $n/b[. = 2]/string()",
            "\"2\"",
        ),
        (
            "for $i in (3, 1, 2) order by $i return <i>{$i}</i>",
            "<i>1</i>\n<i>2</i>\n<i>3</i>",
        ),
    ] {
        let plan = Arc::new(plan(q, &NO_LIBRARIES));
        let serialized = |seq: &Sequence| {
            let params = Params {
                omit_xml_declaration: true,
                ..Params::for_method(Method::Adaptive)
            };
            serialize(seq, &params).unwrap()
        };
        for old_evaluation in [false, true] {
            let dc = || DynamicContext {
                old_evaluation,
                ..DynamicContext::default()
            };
            assert_eq!(evaluate(&plan, &dc()).unwrap(), expected, "{q}");
            let (items, _) = evaluate_updating(&plan, &dc()).unwrap();
            assert_eq!(serialized(&items), expected, "{q}");
            let (items, _run) = evaluate_kept(Arc::clone(&plan), dc()).unwrap();
            assert_eq!(serialized(&items), expected, "{q}");
            let dc = dc();
            let items: Vec<Item> = urdr_xq_exec::evaluate(&plan, &dc)
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(serialized(&Sequence::from(items)), expected, "{q}");
            let document = evaluate_to_document(&plan, &dc, None).unwrap();
            assert_eq!(document.len(), 1, "{q}");
        }
    }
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
        // A turn of a quantifier is a chance to stop too, and the stop is
        // not an error a query can catch.
        "trace(0, 'now'), (some $x in $k satisfies $x lt 0)",
        "try { trace(0, 'now'), $k ! local:one(.) } catch * { 0 }",
        "trace(0, 'now'), $k ! (typeswitch (.) case xs:integer return local:one(.) default return ())",
        "trace(0, 'now'), $k ! map { 'k': local:one(.) }",
        "<e>{trace(0, 'now'), $k ! document { local:item(.) }}</e>",
    ] {
        let q = format!(
            "declare function local:one($x) {{ $x + 1 }}; \
             declare function local:item($x) {{ <i>{{$x}}</i> }}; \
             declare function local:f($k) {{ {body} }}; count(local:f(1 to 1000))"
        );
        let e = both_with(&q, &NO_LIBRARIES, cancelling).unwrap_err();
        assert_eq!(e.prefixed_code(), "urdr:CANC0001", "{body}");
        // And as the body of the query.
        let q = format!(
            "declare function local:one($x) {{ $x + 1 }}; \
             declare function local:item($x) {{ <i>{{$x}}</i> }}; \
             declare variable $k := 1 to 1000; {body}"
        );
        let e = both_with(&q, &NO_LIBRARIES, cancelling).unwrap_err();
        assert_eq!(e.prefixed_code(), "urdr:CANC0001", "{body}");
    }
    // A parsed tree finds the descendants of a name itself, and each node
    // it finds is a chance to stop.
    for body in [
        "trace(0, 'now'), $d ! descendant::i",
        "trace(0, 'now'), $d ! descendant::i[. ne '0']",
        "trace(0, 'now'), $d ! descendant::i[last()]",
        "trace(0, 'now'), $d ! descendant::i[2000]",
        "trace(0, 'now'), $d ! descendant-or-self::*[position() le 1500]",
        "trace(0, 'now'), $d ! descendant::text()",
        "trace(0, 'now'), $d//i",
        "<e>{trace(0, 'now'), $d ! descendant::i}</e>",
    ] {
        let q = format!(
            "declare function local:f($d) {{ {body} }}; \
             count(local:f(parse-xml('<r>' || string-join((1 to 2000) ! '<i>1</i>') || '</r>')))"
        );
        let e = both_with(&q, &NO_LIBRARIES, cancelling).unwrap_err();
        assert_eq!(e.prefixed_code(), "urdr:CANC0001", "{body}");
        let q = format!(
            "declare function local:none() {{ () }}; \
             let $d := parse-xml('<r>' || string-join((1 to 2000) ! '<i>1</i>') || '</r>') \
             return ({body})"
        );
        let e = both_with(&q, &NO_LIBRARIES, cancelling).unwrap_err();
        assert_eq!(e.prefixed_code(), "urdr:CANC0001", "{body}");
    }
    // Every node an axis step visits is a chance to stop, with or
    // without predicates, on a forward axis and a reverse one, walked or
    // found by the tree. Two thousand nodes follow the host's word.
    for body in [
        "trace(0, 'now'), $d ! i",
        "trace(0, 'now'), $d ! i[. ne '0']",
        "trace(0, 'now'), $d ! i[last()]",
        "trace(0, 'now'), $d ! i[2000]",
        "trace(0, 'now'), $d ! i[position() le 1000]",
        "trace(0, 'now'), $d ! nope",
        "trace(0, 'now'), $d ! descendant::i",
        "trace(0, 'now'), $d ! descendant::i[. ne '0']",
        "trace(0, 'now'), $d ! descendant::nope",
        "trace(0, 'now'), $d ! descendant-or-self::node()[self::i]",
        "trace(0, 'now'), $d/i",
        "trace(0, 'now'), $d/i/text()",
        "trace(0, 'now'), $d/i[. ne '0']/..",
        "<e>{trace(0, 'now'), $d ! i}</e>",
        "trace(0, 'now'), (if ($d ! nope) then 1 else 2)",
        "let $l := $d ! i[2000] return (trace(0, 'now'), $l ! preceding-sibling::i)",
        "let $l := $d ! i[2000] return (trace(0, 'now'), $l ! preceding-sibling::i[. ne '0'])",
        "let $l := $d ! i[2000] return (trace(0, 'now'), $l ! preceding-sibling::i[last()])",
        "let $l := $d ! i[2000] return (trace(0, 'now'), $l ! preceding-sibling::nope)",
        "let $l := $d ! i[2000] return (trace(0, 'now'), $l ! preceding-sibling::nope[1])",
        "let $l := $d ! i[2000] return (trace(0, 'now'), $l/preceding-sibling::i/text())",
    ] {
        let q = format!(
            "declare function local:f($d) {{ {body} }}; \
             count(local:f(document {{ (1 to 2000) ! <i>{{.}}</i> }}))"
        );
        let e = both_with(&q, &NO_LIBRARIES, cancelling).unwrap_err();
        assert_eq!(e.prefixed_code(), "urdr:CANC0001", "{body}");
        let q = format!(
            "declare function local:none() {{ () }}; \
             let $d := document {{ (1 to 2000) ! <i>{{.}}</i> }} return ({body})"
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
        "document { map { '#rise': 1 }, $o }",
        "<e>{document { $o, map { '#rise': 1 } }}</e>",
        "<e>{typeswitch ($o) case xs:integer return map { '#rise': $o } default return ()}</e>",
        "<e>{try { error() } catch * { map { '#rise': $o } }}</e>",
        "<e>{local:rises($m), document { local:rises($o) }}</e>",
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
        "let $x := <e xmlns:u='urn:u'>{document { <c/> }}</e> return $x/c ! in-scope-prefixes(.)",
        "let $x := <e xmlns:u='urn:u'>{document { local:item($o) }}</e> \
         return $x/i ! in-scope-prefixes(.)",
        "let $x := <e xmlns:u='urn:u'>{typeswitch ($o) case xs:integer return <c/> \
         default return ()}</e> return $x/c ! in-scope-prefixes(.)",
        "let $x := <e xmlns:u='urn:u'>{try { <c/> } catch * { () }}</e> \
         return $x/c ! in-scope-prefixes(.)",
        "let $y := <y xmlns:v='urn:v'><z/></y> \
         let $x := <e xmlns:u='urn:u'>{document { $y/z }}</e> return $x/z ! in-scope-prefixes(.)",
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

#[test]
fn a_document_node_of_another_module_is_copied_under_both_modes() {
    // A library module makes a document node under its own
    // `copy-namespaces` mode, and the main module, which keeps and
    // inherits, puts it into an element. The node is copied twice: into
    // the document under the module's mode, where `no-preserve` drops
    // the namespace it does not use, and out of it under the main
    // module's, where it inherits the namespace of the element. Only a
    // document constructor that keeps and inherits itself gives its
    // content to the element directly.
    for (mode, expected) in [
        ("preserve, inherit", "\"u\"\n\"v\"\n\"xml\""),
        ("preserve, no-inherit", "\"u\"\n\"v\"\n\"xml\""),
        ("no-preserve, inherit", "\"u\"\n\"xml\""),
        ("no-preserve, no-inherit", "\"u\"\n\"xml\""),
    ] {
        let library: &'static str = Box::leak(
            format!(
                "module namespace c = 'urn:c'; \
                 declare copy-namespaces {mode}; \
                 declare function c:doc($n) {{ document {{ $n }} }}; \
                 declare function c:late($n) {{ if (exists($n)) then document {{ $n }} else () }};"
            )
            .into_boxed_str(),
        );
        let libraries = Libraries(Box::leak(Box::new([("urn:c", library)])));
        for call in ["c:doc($y/z)", "c:late($y/z)", "(1, c:doc($y/z))[2]"] {
            let body = format!(
                "let $y := <y xmlns:v='urn:v'><z/></y> \
                 let $x := <e xmlns:u='urn:u'>{{ {call} }}</e> \
                 return sort($x/z ! in-scope-prefixes(.))"
            );
            for q in [
                format!("import module namespace c = 'urn:c'; {body}"),
                format!(
                    "import module namespace c = 'urn:c'; \
                     declare function local:main() {{ {body} }}; local:main()"
                ),
            ] {
                assert_eq!(
                    both_with(&q, &libraries, DynamicContext::default).unwrap(),
                    expected,
                    "{mode}: {q}"
                );
            }
        }
    }
}

/// The places of a host that wrote the query up to offset `known` itself
/// and generated the rest.
#[derive(Debug)]
struct Written {
    known: u32,
}

impl ErrorPlaces for Written {
    fn place(&self, span: Span) -> Option<ErrorPlace> {
        (span.start < self.known).then(|| ErrorPlace {
            module: "urn:written".into(),
            line: span.start,
            column: span.end - span.start,
        })
    }
}

#[test]
fn a_handler_learns_the_place_of_the_error_from_the_host() {
    // `$err:module`, `$err:line-number` and `$err:column-number` are what
    // the host says of the place the error was raised at, and an error
    // that a handler raises where the host knows no place stays an error
    // of the place the caught one was raised at.
    const BODIES: &[&str] = &[
        "try { $s + 1 } catch * { $err:module, $err:line-number, $err:column-number }",
        "try { local:fails(2) } catch * { $err:module, $err:line-number, $err:column-number }",
        "try { $s + 1 } catch * { error($err:code, 'again') }",
        "try { $s + 1 } catch * { error(xs:QName('local:other')) }",
        "try { $s + 1 } catch * { $m ! error($err:code, 'again') }",
        "try { $s + 1 } catch * { <e>{error($err:code, 'again')}</e> }",
        "try { $s + 1 } catch * { local:fails(2) }",
        "<e>{try { $s + 1 } catch * { 'x', $n/@x }}</e>",
        "(try { $s + 1 } catch * { $m }) ! error(xs:QName('local:taker'))",
        "for $x in (try { $s + 1 } catch * { $m }) return error(xs:QName('local:taker'))",
        "try { try { $s + 1 } catch * { error($err:code, 'again') } } catch * { $err:line-number }",
        "try { $s + 1 } catch err:XPTY0004 { try { error() } catch * { $err:line-number }, \
         $err:line-number }",
    ];
    for body in BODIES {
        let q = framed(body);
        let length = u32::try_from(q.len()).unwrap();
        let start = u32::try_from(q.find(body).unwrap()).unwrap();
        // The host knows every place, none, the `try` and its body but
        // not the handler, and the declarations before the body only.
        let middle = start + u32::try_from(body.find(" catch").unwrap()).unwrap();
        for known in [length, 0, middle, start] {
            let _ = both_with(&q, &NO_LIBRARIES, || DynamicContext {
                error_places: Some(Arc::new(Written { known })),
                ..DynamicContext::default()
            });
        }
    }
    let run = |body: &str, written: usize| {
        let q = framed(body);
        let start = q.find(body).unwrap();
        let known = u32::try_from(start + written).unwrap();
        (
            both_with(&q, &NO_LIBRARIES, || DynamicContext {
                error_places: Some(Arc::new(Written { known })),
                ..DynamicContext::default()
            }),
            u32::try_from(start).unwrap(),
        )
    };
    // The addition is seven bytes after the start of the body.
    let body = "try { $s + 1 } catch * { $err:module, $err:line-number, $err:column-number }";
    let (told, start) = run(body, body.len());
    assert_eq!(told.unwrap(), format!("\"urn:written\"\n{}\n6", start + 6));
    let (untold, _) = run(body, 0);
    assert_eq!(untold.unwrap(), "");
    // Raised again by generated code: the error is one of the addition.
    let body = "try { $s + 1 } catch * { error($err:code, 'again') }";
    let (again, start) = run(body, 14);
    let again = again.unwrap_err();
    assert_eq!(again.message, "again");
    assert_eq!(again.span.start, start + 6);
    // Raised again by code the host wrote: an error of that code.
    let (again, start) = run(body, body.len());
    assert_eq!(again.unwrap_err().span.start, start + 25);
    // An error of whoever takes the handler's items is not the handler's.
    let body = "(try { $s + 1 } catch * { $m }) ! error(xs:QName('local:taker'))";
    let (taker, start) = run(body, 15);
    assert_eq!(taker.unwrap_err().span.start, start + 34);
}

#[test]
fn a_default_collation_goes_with_the_code_and_not_with_the_items() {
    // A library module compares without case and the main module by
    // codepoint. Items handed from one to the other are compared under
    // the collation of the code that compares them, whichever side
    // computes them and however late.
    let library: &'static str = Box::leak(
        format!(
            "module namespace l = 'urn:l'; \
             declare default collation '{CASELESS}'; \
             declare variable $l:v := 'A' = 'a'; \
             declare function l:all() {{ ('A', 'a', 'b') }}; \
             declare function l:pick() {{ ('A', 'a', 'b')[. = 'a'] }}; \
             declare function l:picked() {{ for $x in ('A', 'a', 'b') where $x = 'a' return $x }}; \
             declare function l:each($f) {{ for $x in ('A', 'a', 'b') where $f($x) return $x }}; \
             declare function l:inline() {{ function() {{ 'A' = 'a' }} }}; \
             declare function l:call($f) {{ $f() }}; \
             declare function l:tried() {{ try {{ error() }} catch * {{ 'A' = 'a' }} }}; \
             declare function l:switched($x) {{ typeswitch ($x) case xs:string return $x = 'a' \
               default return () }}; \
             declare function l:some($x) {{ some $y in $x satisfies $y = 'a' }};"
        )
        .into_boxed_str(),
    );
    let libraries = Libraries(Box::leak(Box::new([("urn:l", library)])));
    for (body, expected) in [
        ("count(l:pick())", "2"),
        ("count(l:picked())", "2"),
        ("count(l:all()[. = 'a'])", "1"),
        ("count(l:each(function($x) { $x = 'a' }))", "1"),
        ("count(for $x in l:pick() where $x = 'A' return $x)", "1"),
        ("count(for $x in l:picked() where $x = 'A' return $x)", "1"),
        ("l:picked() ! (. = 'A')", "true()\nfalse()"),
        ("l:inline()()", "true()"),
        ("l:call(function() { 'A' = 'a' })", "false()"),
        ("$l:v", "true()"),
        ("l:tried(), 'A' = 'a'", "true()\nfalse()"),
        (
            "l:switched('A'), l:some('A'), 'A' = 'a'",
            "true()\ntrue()\nfalse()",
        ),
        ("some $x in l:all() satisfies $x = 'B'", "false()"),
        (
            "<e>{l:picked() ! <i>{. = 'A'}</i>}</e>",
            "<e><i>true</i><i>false</i></e>",
        ),
    ] {
        // From the body of the query, and from a function of the main
        // module, whose body runs from steps too.
        for q in [
            format!("import module namespace l = 'urn:l'; {body}"),
            format!(
                "import module namespace l = 'urn:l'; \
                 declare function local:main() {{ {body} }}; local:main()"
            ),
        ] {
            assert_eq!(
                both_with(&q, &libraries, DynamicContext::default).unwrap(),
                expected,
                "{q}"
            );
        }
    }
}
