//! Under `LowerOptions::rising_maps`, a map that has the host's key and
//! is an item of an element's content is not part of the content: the
//! element constructor gives it after the element. An XSLT host uses
//! this for its `xsl:result-document` markers, which it used to take out
//! of the content itself, with a `let` around every element constructor.
//! Each query here is asked both ways and the answers must agree.

use std::collections::HashMap;

use urdr_xdm::Sequence;
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, VarName, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, Op, lower_with};
use urdr_xq_syntax::{Language, Version};

use crate::built_in_place::PROLOG;

const KEY: &str = "#rise";

/// Two rising maps, a map without the key, and what a host generated
/// around an element before: the content computed first, the element
/// made of what is not a rising map, and the rising maps after it.
const MAPS: &str = "
declare variable $m1 := map { '#rise': 1, 'n': 'm1' };
declare variable $m2 := map { '#rise': (), 'n': 'm2' };
declare variable $other := map { 'n': 'other' };
declare function local:old($name, $content) {
  let $rising := function($i) { $i instance of map(*) and map:contains($i, '#rise') }
  return (
    element { $name } { $content[not($rising(.))] },
    $content[$rising(.)]
  )
};
";

fn plan(q: &str, rising: bool) -> Result<Op, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).map_err(|e| e.code().to_string())?;
    lower_with(
        &module,
        &LowerOptions {
            rising_maps: rising.then_some(KEY),
            ..LowerOptions::default()
        },
    )
    .map_err(|e| format!("{e:?}"))
}

/// The items written out: a node as `local:d` writes it, a map as `#`
/// and its `n` entry, anything else as its string.
fn written(items: Sequence) -> String {
    let q = format!(
        "{PROLOG}declare variable $r external; \
         string-join(for $i in $r return \
           if ($i instance of node()) then local:d($i) \
           else if ($i instance of map(*)) then concat('#', $i?n) \
           else string($i), ' ')"
    );
    let name = VarName {
        namespace: "".into(),
        local: "r".into(),
    };
    let dc = DynamicContext {
        variables: HashMap::from([(name, items)]),
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan(&q, false).unwrap(), &dc).unwrap();
    serialize(&seq, &Params::for_method(Method::Text)).unwrap()
}

fn run(q: &str, rising: bool) -> Result<String, String> {
    let plan = plan(q, rising)?;
    evaluate_to_sequence(&plan, &DynamicContext::default())
        .map(written)
        .map_err(|e| e.code.to_string())
}

/// `q` with each `%name{ content %}` as an element constructor.
fn rising(q: &str) -> String {
    expand(q, |name| format!("element {name} {{"), "}")
}

/// `q` with each `%name{ content %}` as the call a host generated.
fn lifted(q: &str) -> String {
    expand(q, |name| format!("local:old('{name}', ("), "))")
}

fn expand(q: &str, open: impl Fn(&str) -> String, close: &str) -> String {
    let mut out = String::new();
    let mut rest = q;
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        if let Some(after) = rest.strip_prefix('}') {
            out.push_str(close);
            rest = after;
        } else {
            let end = rest.find('{').unwrap();
            out.push_str(&open(&rest[..end]));
            rest = &rest[end + 1..];
        }
    }
    out.push_str(rest);
    out
}

/// The answer of `body` under the option, which must be the answer of
/// the generated form without it.
fn both_with(prolog: &str, body: &str) -> Result<String, String> {
    let q = format!("{PROLOG}{MAPS}{prolog}{body}");
    let (new, old) = (run(&rising(&q), true), run(&lifted(&q), false));
    assert_eq!(new, old, "{body}");
    new
}

fn both(body: &str) -> Result<String, String> {
    both_with("", body)
}

#[test]
fn a_rising_map_follows_the_element() {
    for (body, expected) in [
        ("%e{ $m1 %}", "<e{}></> #m1"),
        ("%e{ 'a', $m1, 'b' %}", "<e{}>[a b]</> #m1"),
        ("%e{ $m1, <x/>, $m2, 1 %}", "<e{}><x{}></>[1]</> #m1 #m2"),
        ("%e{ $m2, $m1, $m2 %}", "<e{}></> #m2 #m1 #m2"),
        ("%e{ text {'a'}, $m1, text {'b'} %}", "<e{}>[ab]</> #m1"),
        ("%e{ attribute a {1}, $m1, 'x' %}", "<e{} @a{}=1>[x]</> #m1"),
        ("%e{ () %}", "<e{}></>"),
        ("0, %e{ $m1 %}, 9", "0 <e{}></> #m1 9"),
        (
            "for $i in 1 to 2 return %e{ $i, $m1 %}",
            "<e{}>[1]</> #m1 <e{}>[2]</> #m1",
        ),
        ("count(%e{ $m1, $m2 %})", "3"),
        ("%e{ $m1 %}[2]?n", "m1"),
        ("boolean(%e{ $m1 %}[1])", "true"),
    ] {
        assert_eq!(both(body), Ok(expected.to_owned()), "{body}");
    }
}

#[test]
fn it_rises_through_every_element_around_it() {
    for (body, expected) in [
        ("%a{ %b{ $m1 %} %}", "<a{}><b{}></></> #m1"),
        (
            "%a{ 1, %b{ 2, $m1, %c{ $m2 %}, 3 %}, 4 %}",
            "<a{}>[1]<b{}>[2]<c{}></>[3]</>[4]</> #m1 #m2",
        ),
        (
            "%a{ $m2, %b{ $m1 %}, $m2 %}",
            "<a{}><b{}></></> #m2 #m1 #m2",
        ),
        (
            "%a{ for $i in 1 to 2 return %b{ if ($i = 2) then $m1 else $m2 %} %}",
            "<a{}><b{}></><b{}></></> #m2 #m1",
        ),
        (
            "%a{ $one ! %b{ ., $m1 %}, <x>{ 1 }</x> %}",
            "<a{}><b{}>[1]</><x{}>[1]</></> #m1",
        ),
        (
            "%a{ let $b := %b{ $m1 %} return ($b, $b) %}",
            "<a{}><b{}></><b{}></></> #m1 #m1",
        ),
        (
            "%a{ (# urdr:xpath1-compatibility no #) { %b{ $m1 %} } %}",
            "<a{}><b{}></></> #m1",
        ),
        (
            "%a{ try { %b{ $m1 %} } catch * { 'no' } %}",
            "<a{}><b{}></></> #m1",
        ),
    ] {
        assert_eq!(both(body), Ok(expected.to_owned()), "{body}");
    }
}

#[test]
fn it_rises_out_of_what_functions_build() {
    let prolog = "
declare function local:walked($x) { %f{ $x, $m1 %} };
declare function local:typed($x) as item()* { %f{ $x, $m1 %} };
declare function local:items($x) { $x, $m2 };
declare function local:deep($n) { if ($n = 0) then $m1 else %d{ $n, local:deep($n - 1) %} };
";
    for (body, expected) in [
        ("%a{ local:walked(1) %}", "<a{}><f{}>[1]</></> #m1"),
        ("%a{ local:typed(1) %}", "<a{}><f{}>[1]</></> #m1"),
        ("%a{ local:items(1) %}", "<a{}>[1]</> #m2"),
        (
            "%a{ local:walked#1(1), local:typed#1(2) %}",
            "<a{}><f{}>[1]</><f{}>[2]</></> #m1 #m1",
        ),
        (
            "%a{ function($x) { %g{ $x, $m2 %} }(1) %}",
            "<a{}><g{}>[1]</></> #m2",
        ),
        (
            "%a{ local:deep(3) %}",
            "<a{}><d{}>[3]<d{}>[2]<d{}>[1]</></></></> #m1",
        ),
        ("local:walked(1)", "<f{}>[1]</> #m1"),
        ("local:deep(1)", "<d{}>[1]</> #m1"),
    ] {
        assert_eq!(both_with(prolog, body), Ok(expected.to_owned()), "{body}");
    }
}

#[test]
fn only_an_item_of_element_content_rises() {
    for (body, code) in [
        // Any other map, and a function item.
        ("%e{ $other %}", "XQTY0105"),
        ("%e{ $m1, $other %}", "XQTY0105"),
        ("%e{ $m1, true#0 %}", "XQTY0105"),
        // The member of an array is not an item of the content.
        ("%e{ [$m1] %}", "XQTY0105"),
        ("%e{ [1, [$m1]] %}", "XQTY0105"),
        // A document node cannot hold it, at any depth.
        ("document { $m1 }", "XQTY0105"),
        ("document { %e{ $m1 %} }", "XQTY0105"),
        ("document { <x>{ %e{ $m1 %} }</x> }", "XQTY0105"),
        ("%a{ document { $m1 } %}", "XQTY0105"),
        ("%a{ document { %e{ $m1 %} } %}", "XQTY0105"),
        ("%a{ <x>{ document { %e{ 1, $m1 %} } }</x> %}", "XQTY0105"),
        // Nor the value of any other node.
        ("attribute a { $m1 }", "FOTY0013"),
        ("%e{ attribute a { $m1 } %}", "FOTY0013"),
        ("text { $m1 }", "FOTY0013"),
        ("comment { $m1 }", "FOTY0013"),
        ("<e a='{ $m1 }'/>", "FOTY0013"),
        // An error of the content, with or without a map before it.
        ("%e{ $m1, 1 div 0 %}", "FOAR0001"),
        ("%a{ %e{ $m1 %}, attribute late {1} %}", "XQTY0024"),
    ] {
        assert_eq!(both(body), Err(code.to_owned()), "{body}");
    }
    // A direct constructor is an element constructor like any other.
    for (body, expected) in [
        ("<e>{ $m1 }</e>", "<e{}></> #m1"),
        (
            "<a><b>{ 1, $m1 }</b>{ $m2 }</a>",
            "<a{}><b{}>[1]</></> #m1 #m2",
        ),
    ] {
        let q = format!("{PROLOG}{MAPS}{body}");
        assert_eq!(run(&q, true), Ok(expected.to_owned()), "{body}");
        assert_eq!(run(&q, false), Err("XQTY0105".to_owned()), "{body}");
    }
    // What a caught error leaves behind does not rise.
    assert_eq!(
        both("%a{ try { %b{ $m1, error() %} } catch * { 'caught' }, $m2 %}"),
        Ok("<a{}>[caught]</> #m2".to_owned())
    );
}

#[test]
fn without_the_option_a_map_in_content_is_an_error() {
    for body in ["element e { $m1 }", "<a>{ <b>{ $m2 }</b> }</a>"] {
        let q = format!("{PROLOG}{MAPS}{body}");
        assert_eq!(run(&q, false), Err("XQTY0105".to_owned()), "{body}");
    }
}

#[test]
fn under_xslt_attribute_rules_a_rising_map_is_other_content() {
    for (body, expected) in [
        (
            "%e{ urdr:attributes-first((attribute a {1}, attribute a {2}, $m1, 'x')) %}",
            Ok("<e{} @a{}=2>[x]</> #m1"),
        ),
        (
            "%e{ urdr:attributes-first(($m1, attribute a {1})) %}",
            Err("XTDE0410"),
        ),
        (
            "%e{ urdr:attributes-first((%f{ attribute a {1}, $m1 %}, attribute b {1})) %}",
            Err("XTDE0410"),
        ),
        (
            "%e{ urdr:attributes-first((attribute b {1}, %f{ urdr:attributes-first(($m1, 'y')) %})) %}",
            Ok("<e{} @b{}=1><f{}>[y]</></> #m1"),
        ),
    ] {
        assert_eq!(
            both(body),
            expected.map(str::to_owned).map_err(str::to_owned),
            "{body}"
        );
    }
}

#[test]
fn elements_with_rising_maps_are_not_built_apart() {
    // One tree for the result, not one more for each element. Trees other
    // tests make at the same time are counted too, so a count is only
    // ever too high: try a few times.
    let _counting = crate::counting_trees::begin();
    const N: u64 = 20_000;
    for (content, maps) in [
        ("<a>{ $i, $m1 }</a>", N),
        (
            "<a>{ <b>{ if ($i mod 2 = 0) then $m1 else $i }</b> }</a>",
            N / 2,
        ),
        ("local:f($i)", N),
    ] {
        let q = format!(
            "{MAPS}declare function local:f($i) {{ <a>{{ $i, $m2 }}</a> }}; \
             let $r := <r>{{ for $i in 1 to {N} return {content} }}</r> \
             return (count($r[1]/*), count($r))"
        );
        let plan = plan(&q, true).unwrap();
        let fewest = (0..5)
            .map(|_| {
                let before = urdr_xdm::TreeId::allocated();
                let seq = evaluate_to_sequence(&plan, &DynamicContext::default()).unwrap();
                let made = urdr_xdm::TreeId::allocated() - before;
                assert_eq!(written(seq), format!("{N} {}", maps + 1), "{q}");
                made
            })
            .min()
            .unwrap();
        assert!(fewest < N / 4, "{fewest} trees for {N} elements: {q}");
    }
}
