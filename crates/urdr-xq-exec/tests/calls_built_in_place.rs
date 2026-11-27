//! A call of a declared function in the content of an element or
//! document constructor builds what the function's body constructs
//! straight into the open node, where the function declares no result
//! type (performance review of 25 Nov 2026, finding Q4, stage 4). So
//! does a dynamic call of a named reference to such a function. The
//! nodes, their namespaces and the errors must be those of the copy the
//! call's result used to be, so each case here is asked both ways: with
//! the call where the walk reaches it, and bound to a variable first,
//! which runs the function on its own and copies its result. The same is
//! asked of functions the walk leaves alone (a declared result type, a
//! memo, a partial application, an inline function), and every answer
//! must agree.

use urdr_xq_analyze::{ModuleResolver, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, DynamicError, Interrupt, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, ModulePlace, lower_with};
use urdr_xq_syntax::{Language, Version};

use super::built_in_place::{FRAMES, NAMESPACED, PROLOG, run, run_with};

/// Functions whose body holds the content `C`, each with the call that
/// gives it: a body that is the content, one that reaches it through a
/// conditional, typed parameters, a call inside a call with recursion, a
/// call for some turns of a loop only, a call under a pragma, and calls
/// of a function item that names the function.
const WALKED: &[(&str, &str)] = &[
    ("declare function local:c() { C };", "local:c()"),
    (
        "declare function local:c($x) { if ($x = 1) then (C) else () };",
        "local:c($one)",
    ),
    (
        "declare function local:c($x as xs:integer, $s as xs:string?) { $x ! (C) };",
        "local:c($one, ())",
    ),
    (
        "declare function local:in($x) { for $i in $x return (C) };
         declare function local:c($x, $n) {
           if ($n = 0) then local:in($x) else ((), local:c($x, $n - 1))
         };",
        "local:c($one, 3)",
    ),
    (
        "declare function local:c($x) { C };",
        "for $i in (0, $one) return if ($i = 1) then local:c($i) else ()",
    ),
    (
        "declare function local:c() { C };",
        "(# urdr:static-base-uri http://example.com/b/ #) { $one ! local:c() }",
    ),
    (
        "declare function local:c($x) { C };",
        "let $f := local:c#1 return $f($one)",
    ),
    (
        "declare function local:c($x, $y) { if ($x = $y) then (C) else () };",
        "for $i in $one return (map { 1: local:c#2 })($i)($i, $one)",
    ),
];

/// The same through functions that are called as before: the result has
/// a declared type to be checked against, or is kept for the next call,
/// or the function item is more than the function's name.
const CALLED: &[(&str, &str)] = &[
    ("declare function local:c() as item()* { C };", "local:c()"),
    (
        "declare %Q{urn:urdr:internal}memo function local:c($x) { C };",
        "local:c($one)",
    ),
    (
        "declare function local:c($x) as item()* { C };",
        "let $f := local:c#1 return $f($one)",
    ),
    (
        "declare function local:c($x, $y) { C };",
        "let $f := local:c(?, 2) return $f($one)",
    ),
    ("declare variable $f := function($x) { C };", "$f($one)"),
    // A function item coerced to a type it does not have already.
    (
        "declare function local:c($x as xs:integer) { C };
         declare function local:k($f as function(item()*) as item()*) { $f };",
        "local:k(local:c#1)($one)",
    ),
];

/// The query that asks for `frame` with `call` at its `X`, the call
/// bound to a variable first where `apart`.
fn query(setters: &str, functions: &str, frame: &str, call: &str, apart: bool) -> String {
    let built = if apart {
        frame
            .replace('X', "$v")
            .replace("LET", &format!("let $v := ({call}) return"))
    } else {
        frame
            .replace("LET", "let $v := 0 return")
            .replace('X', call)
    };
    format!("{setters}{PROLOG}{functions}local:d({built})")
}

/// `content` in `frame` under the prolog setters `setters`, asked both
/// ways through each of [`WALKED`] and [`CALLED`]: the answers agree,
/// and the one answer is returned.
fn both_under(setters: &str, frame: &str, content: &str) -> Result<String, String> {
    let mut answer = None;
    for (declarations, call) in WALKED.iter().chain(CALLED) {
        let functions = declarations.replace('C', content);
        let a = query(setters, &functions, frame, call, false);
        let b = query(setters, &functions, frame, call, true);
        let (ra, rb) = (run(&a), run(&b));
        assert_eq!(ra, rb, "in place: {a}\napart: {b}");
        match &answer {
            None => answer = Some(ra),
            Some(first) => assert_eq!(first, &ra, "{a}"),
        }
    }
    answer.unwrap()
}

fn both(frame: &str, content: &str) -> Result<String, String> {
    both_under("", frame, content)
}

fn ok(frame: &str, content: &str) -> String {
    both(frame, content).unwrap_or_else(|e| panic!("{frame} with {content}: {e}"))
}

fn err(frame: &str, content: &str) -> String {
    match both(frame, content) {
        Ok(v) => panic!("{frame} with {content}: no error, but {v}"),
        Err(e) => e,
    }
}

#[test]
fn elements_a_function_builds_have_the_namespaces_of_their_copies() {
    for frame in FRAMES {
        for content in NAMESPACED {
            let _ = both(frame, content);
        }
    }
    // The copy inherits what its new parent has, declares what it needs,
    // and an element in no namespace undeclares the default.
    assert_eq!(
        ok(FRAMES[1], "<e><f/></e>"),
        "<a{urn:d} =urn:d q=urn:q r=urn:r @r:x{urn:r}=1><e{} q=urn:q r=urn:r><f{} q=urn:q r=urn:r></></></>"
    );
    // A prefix the parent binds otherwise is declared again.
    assert_eq!(
        ok(FRAMES[2], "<p:e xmlns:p='urn:other'><p:f/></p:e>"),
        "<p:a{urn:p} p=urn:p><p:e{urn:other} p=urn:other><p:f{urn:other} p=urn:other></></></>"
    );
    // A function called inside direct constructors does not see their
    // namespace declarations: its element is in no namespace, and in the
    // copy it undeclares the default namespace of its new parent.
    assert_eq!(
        ok(FRAMES[4], "<e/>"),
        "<a{urn:d} =urn:d p=urn:pa><b{urn:d} =urn:d p=urn:pa><e{} p=urn:pa></></></>"
    );
}

#[test]
fn attributes_and_namespace_nodes_of_a_function_join_the_open_element() {
    let contents = [
        "attribute x {1}",
        "attribute {QName('urn:n', 'x')} {1}",
        "attribute {QName('urn:n', 'n:x')} {1}",
        "attribute {QName('urn:m', 'ns0:x')} {1}, attribute {QName('urn:n', 'y')} {2}",
        "attribute {QName('urn:other', 'p:x')} {1}",
        "attribute {QName('urn:other', 'q:x')} {1}, attribute {QName('urn:r', 'x')} {2}",
        "attribute xml:id {'  a  b '}, attribute xml:space {'preserve'}",
        "namespace w {'urn:w'}",
        "namespace w {'urn:w'}, attribute {QName('urn:w', 'w:x')} {1}, attribute {QName('urn:w2', 'w:y')} {1}",
        "namespace q {'urn:elsewhere'}",
        "namespace {''} {'urn:dflt'}",
        "namespace p {'urn:clash'}",
        "namespace z {'urn:clash'}",
        "namespace ns0 {'urn:clash'}",
        "attribute x {1}, attribute x {2}",
        "<e/>, attribute x {1}",
        "'t', namespace w {'urn:w'}",
        "comment {'c'}, attribute x {1}",
    ];
    for frame in FRAMES {
        for content in contents {
            let _ = both(frame, content);
        }
    }
    assert_eq!(
        ok(FRAMES[0], "attribute {QName('urn:n', 'x')} {1}"),
        "<a{} ns0=urn:n @ns0:x{urn:n}=1></>"
    );
    assert_eq!(
        err(FRAMES[0], "attribute x {1}, attribute x {2}"),
        "XQDY0025"
    );
    assert_eq!(err(FRAMES[0], "<e/>, attribute x {1}"), "XQTY0024");
    assert_eq!(err(FRAMES[3], "namespace z {'urn:clash'}"), "XQDY0102");
    assert_eq!(err(FRAMES[6], "attribute x {1}"), "XPTY0004");
    // What the caller wrote before the call counts as the content the
    // function's attribute comes after, and as the attribute it repeats.
    assert_eq!(err("LET <a>{ <b/>, X }</a>", "attribute x {1}"), "XQTY0024");
    assert_eq!(err("LET <a x='0'>{ X }</a>", "attribute x {1}"), "XQDY0025");
    assert_eq!(err("LET <a>{ X, X }</a>", "attribute x {1}"), "XQDY0025");
}

#[test]
fn atomic_values_are_joined_across_a_call() {
    for (frame, content, expected) in [
        ("LET <a>{ 1, X, 2 }</a>", "3", "<a{}>[1 3 2]</>"),
        ("LET <a>{ 1, X, 2 }</a>", "3, 4", "<a{}>[1 3 4 2]</>"),
        ("LET <a>{ 1, X, 2 }</a>", "()", "<a{}>[1 2]</>"),
        ("LET <a>{ 1, X, 2 }</a>", "text {'-'}", "<a{}>[1-2]</>"),
        ("LET <a>{ 1, X, 2 }</a>", "text {''}", "<a{}>[12]</>"),
        ("LET <a>{ 1, X, 2 }</a>", "text {()}", "<a{}>[1 2]</>"),
        (
            "LET <a>{ 1, X, 2 }</a>",
            "'x', <e/>, 'y'",
            "<a{}>[1 x]<e{}></>[y 2]</>",
        ),
        (
            "LET <a>{ 1, X, 2 }</a>",
            "[3, [4]], comment {'c'}",
            "<a{}>[1 3 4]<!--c-->[2]</>",
        ),
        ("LET <a>{ X, X }</a>", "'x'", "<a{}>[x x]</>"),
        ("LET <a>{ X }{ X }</a>", "'x'", "<a{}>[xx]</>"),
        (
            "LET <a>{ for $i in 1 to 2 return (X, $i) }</a>",
            "'x'",
            "<a{}>[x 1 x 2]</>",
        ),
    ] {
        assert_eq!(ok(frame, content), expected, "{frame} with {content}");
    }
}

#[test]
fn errors_of_a_function_are_those_of_the_copy() {
    for frame in FRAMES {
        for (content, code) in [
            ("map {}", "XQTY0105"),
            ("<e/>, abs#1", "XQTY0105"),
            // An error in a later operand, after nodes were built.
            ("<e/>, 't', error()", "FOER0000"),
            (
                "for $i in 1 to 3 return if ($i = 3) then error() else <e/>",
                "FOER0000",
            ),
            ("<e>{ <f/>, error() }</e>", "FOER0000"),
            ("comment { 'a--b' }", "XQDY0072"),
            ("processing-instruction xml { 'a' }", "XQDY0064"),
            ("attribute xmlns { 'a' }", "XQDY0044"),
            ("namespace xmlns { 'urn:a' }", "XQDY0101"),
            ("element { 'zz:undeclared' } {}", "XQDY0074"),
            ("<e>{ attribute x {1}, attribute x {2} }</e>", "XQDY0025"),
            ("<e>{ 1, attribute x {1} }</e>", "XQTY0024"),
        ] {
            assert_eq!(err(frame, content), code, "{frame} with {content}");
        }
    }
}

#[test]
fn what_cannot_be_added_is_found_before_a_later_error_of_the_body() {
    // Built into the open node, the items of a body are added as they
    // come, so the attribute that cannot be added is reported, and not
    // the error the body would raise after it. A function called as
    // before computes its whole result first. Both are errors, and
    // XQuery lets either be the one raised (section 2.3.4).
    for (content, code) in [
        ("<e/>, attribute x {1}, error()", "XQTY0024"),
        ("attribute x {1}, attribute x {2}, error()", "XQDY0025"),
        ("map {}, error()", "XQTY0105"),
    ] {
        for (declarations, call) in WALKED {
            let functions = declarations.replace('C', content);
            let q = query("", &functions, FRAMES[0], call, false);
            assert_eq!(run(&q), Err(code.to_owned()), "{q}");
        }
        for (declarations, call) in CALLED {
            let functions = declarations.replace('C', content);
            let q = query("", &functions, FRAMES[0], call, false);
            assert_eq!(run(&q), Err("FOER0000".to_owned()), "{q}");
        }
    }
    // An error of the body that comes first is the one raised, either
    // way.
    for content in [
        "attribute x { error() }, map {}",
        "<e>{ error() }</e>, map {}",
    ] {
        assert_eq!(err(FRAMES[0], content), "FOER0000", "{content}");
    }
}

#[test]
fn a_failed_call_leaves_nothing_behind() {
    let functions = "
        declare function local:c($n) {
          for $i in 1 to $n return if ($i = 3) then error() else <b>{$i}</b>
        };";
    // Nodes were built into the parent before the error: the parent is
    // abandoned whole.
    let q = format!(
        "{PROLOG}{functions}let $r := <r>{{ try {{ <a>{{ local:c(3) }}</a> }} catch * {{ 'caught' }} }}</r> \
         return local:d($r)"
    );
    assert_eq!(run(&q), Ok("<r{}>[caught]</>".to_owned()), "{q}");
    // An error caught inside the content: what the call gave before it
    // is not there either, and the rest of the content is.
    let q = format!(
        "{PROLOG}{functions}local:d(<r>{{ for $n in (2, 3) return try {{ local:c($n) }} catch * {{ 'caught' }}, \
         <z/> }}</r>)"
    );
    assert_eq!(
        run(&q),
        Ok("<r{}><b{}>[1]</><b{}>[2]</>[caught]<z{}></></>".to_owned()),
        "{q}"
    );
    // A `try` inside the body.
    let q = format!(
        "{PROLOG}declare function local:t() {{ <b/>, try {{ <c/>, error() }} catch * {{ 'caught' }}, <z/> }};
         local:d(<r>{{ local:t() }}</r>)"
    );
    assert_eq!(
        run(&q),
        Ok("<r{}><b{}></>[caught]<z{}></></>".to_owned()),
        "{q}"
    );
}

/// Fewer parents than [`FRAMES`], for there are many modes. The last
/// two build the parent of the call under a construction mode of their
/// own, which may differ from the one the function's body has.
const MODE_FRAMES: [&str; 5] = [
    FRAMES[1],
    FRAMES[3],
    FRAMES[6],
    "LET (# urdr:construction preserve #) { <b>{ X }</b> }",
    "LET (# urdr:construction strip #) { <b>{ X }</b> }",
];

/// Every content in every one of [`MODE_FRAMES`] under one construction
/// mode and one copy-namespaces mode. Each of the eight pairs of modes
/// is a test of its own: together they ask some 29,000 queries, which
/// took more than a minute one after another, and the runner starts
/// tests side by side.
fn modes_decide_as_before(construction: &str, preserve: &str, inherit: &str) {
    let source = "let $s := <s:src xmlns:s='urn:s' xmlns:q='urn:qq' a='1'><s:k/></s:src> return ";
    let setters = format!(
        "declare construction {construction}; \
         declare copy-namespaces {preserve}, {inherit};"
    );
    for frame in MODE_FRAMES {
        for content in NAMESPACED {
            let _ = both_under(&setters, frame, content);
        }
        for content in [
            format!("{source}<e>{{ $s, <f><g/></f> }}</e>"),
            format!("{source}($s, <e xmlns:w='urn:w'><f/></e>)"),
            // The modes of one constructor in the body, set by pragma.
            "(# urdr:construction preserve #) { <e xmlns:w='urn:w'><f/></e> }".to_owned(),
            "(# urdr:construction strip #) { <e xmlns:w='urn:w'><f/></e> }".to_owned(),
            format!(
                "(# urdr:copy-namespaces no-preserve, no-inherit #) \
                 {{ {source}<e xmlns:w='urn:w'>{{ $s, $one ! <f>{{ $s/* }}</f> }}</e> }}"
            ),
        ] {
            both_under(&setters, frame, &content)
                .unwrap_or_else(|e| panic!("{setters} {frame} with {content}: {e}"));
        }
    }
}

#[test]
fn construction_strip_with_preserve_inherit_decides_as_before() {
    modes_decide_as_before("strip", "preserve", "inherit");
}

#[test]
fn construction_strip_with_preserve_no_inherit_decides_as_before() {
    modes_decide_as_before("strip", "preserve", "no-inherit");
}

#[test]
fn construction_strip_with_no_preserve_inherit_decides_as_before() {
    modes_decide_as_before("strip", "no-preserve", "inherit");
}

#[test]
fn construction_strip_with_no_preserve_no_inherit_decides_as_before() {
    modes_decide_as_before("strip", "no-preserve", "no-inherit");
}

#[test]
fn construction_preserve_with_preserve_inherit_decides_as_before() {
    modes_decide_as_before("preserve", "preserve", "inherit");
}

#[test]
fn construction_preserve_with_preserve_no_inherit_decides_as_before() {
    modes_decide_as_before("preserve", "preserve", "no-inherit");
}

#[test]
fn construction_preserve_with_no_preserve_inherit_decides_as_before() {
    modes_decide_as_before("preserve", "no-preserve", "inherit");
}

#[test]
fn construction_preserve_with_no_preserve_no_inherit_decides_as_before() {
    modes_decide_as_before("preserve", "no-preserve", "no-inherit");
}

#[test]
fn a_construction_mode_decides_the_type_of_a_copy_as_before() {
    let frames = MODE_FRAMES;
    // Under `construction strip` an element a function constructs is
    // untyped, and stays so when its copy goes into a parent built under
    // `preserve`.
    assert_eq!(
        both_under("declare construction strip;", FRAMES[0], "<e><f/></e>"),
        Ok("<a{}!untyped><e{}!untyped><f{}!untyped></></></>".to_owned())
    );
    assert_eq!(
        both_under("declare construction strip;", frames[3], "<e><f/></e>"),
        Ok("<b{}><e{}!untyped><f{}!untyped></></></>".to_owned())
    );
    // And one constructed under `preserve` loses its type in a parent
    // built under `strip`.
    assert_eq!(
        both_under("", frames[4], "<e><f/></e>"),
        Ok("<b{}!untyped><e{}!untyped><f{}!untyped></></></>".to_owned())
    );
}

#[test]
fn arguments_are_computed_and_converted_as_for_any_call() {
    // The same function with and without a declared result type.
    let ask = |parameters: &str, body: &str, call: &str| {
        let mut answer = None;
        for result in ["", " as item()*"] {
            let q = format!(
                "{PROLOG}declare variable $one-element := <o><p/></o>/p;
                 declare function local:c({parameters}){result} {{ {body} }};
                 local:d(<a>{{ {call} }}</a>)"
            );
            let r = run(&q);
            match &answer {
                None => answer = Some(r),
                Some(first) => assert_eq!(first, &r, "{q}"),
            }
        }
        answer.unwrap()
    };
    let typed = "$x as xs:integer, $y as xs:double";
    let body = "<e x='{$x}' y='{$y}'/>";
    // An untyped value is cast and an integer promoted.
    assert_eq!(
        ask(typed, body, "local:c(xs:untypedAtomic('1'), 2)"),
        Ok("<a{}><e{} @x{}=1 @y{}=2></></>".to_owned())
    );
    assert_eq!(
        ask(
            typed,
            "<e>{ $y instance of xs:double }</e>",
            "local:c(<v>1</v>, 2)"
        ),
        Ok("<a{}><e{}>[true]</></>".to_owned())
    );
    // An argument of the wrong type, and too many items.
    assert_eq!(
        ask(typed, body, "local:c('a', 2)"),
        Err("XPTY0004".to_owned())
    );
    assert_eq!(
        ask(typed, body, "local:c((1, 2), 2)"),
        Err("XPTY0004".to_owned())
    );
    assert_eq!(
        ask("$x as element()", "<e>{ $x }</e>", "local:c(1)"),
        Err("XPTY0004".to_owned())
    );
    // Every argument is computed before one is converted.
    assert_eq!(
        ask(typed, body, "local:c('a', error())"),
        Err("FOER0000".to_owned())
    );
    // And all of them before the body runs.
    assert_eq!(
        ask(
            "$x, $y",
            "<e>{ xs:integer('body') }</e>",
            "local:c(1, error())"
        ),
        Err("FOER0000".to_owned())
    );
    // The same through a function item, where the number of arguments
    // is checked when the call is made, the function is computed before
    // the arguments, and only one function can be called.
    assert_eq!(
        ask(
            typed,
            body,
            "let $f := local:c#2 return $f(xs:untypedAtomic('1'), 2)"
        ),
        Ok("<a{}><e{} @x{}=1 @y{}=2></></>".to_owned())
    );
    assert_eq!(
        ask(typed, body, "let $f := local:c#2 return $f('a', 2)"),
        Err("XPTY0004".to_owned())
    );
    assert_eq!(
        ask(typed, body, "let $f := local:c#2 return $f('a', error())"),
        Err("FOER0000".to_owned())
    );
    assert_eq!(
        ask(typed, body, "let $f := local:c#2 return $f(1)"),
        Err("XPTY0004".to_owned())
    );
    assert_eq!(
        ask(
            typed,
            body,
            "let $f := (local:c#2, local:c#2) return $f(1, 2)"
        ),
        Err("XPTY0004".to_owned())
    );
    assert_eq!(
        ask(typed, body, "let $f := () return $f(1, error())"),
        Err("XPTY0004".to_owned())
    );
    assert_eq!(
        ask(typed, body, "(1 to 3)(1, 2)"),
        Err("XPTY0004".to_owned())
    );
    assert_eq!(
        ask(typed, body, "(xs:integer('function'))(1, error())"),
        Err("FORG0001".to_owned())
    );
    // The body does not see the caller's context item.
    assert_eq!(
        ask("", "<e>{ . }</e>", "1 ! local:c#0()"),
        Err("XPDY0002".to_owned())
    );
    assert_eq!(
        ask("", "<e>{ . }</e>", "1 ! local:c()"),
        Err("XPDY0002".to_owned())
    );
    assert_eq!(
        ask("$x", "<e>{ $x ! (. + 1) }</e>", "1 ! local:c(.)"),
        Ok("<a{}><e{}>[2]</></>".to_owned())
    );
    // A node passed as an argument is the node itself in the body.
    assert_eq!(
        ask(
            "$x",
            "<e>{ $x is $one-element, $x/.. is $one-element/.. }</e>",
            "local:c($one-element)"
        ),
        Ok("<a{}><e{}>[true true]</></>".to_owned())
    );
}

#[test]
fn a_declared_result_type_is_applied_as_before() {
    // A function with a declared result type is not walked: its result
    // is converted to the type, or rejected, whole.
    for (function, expected) in [
        (
            "declare function local:c() as xs:string { <e>x</e> };",
            Ok("<a{}>[x]</>"),
        ),
        (
            "declare function local:c() as xs:double* { <e>1</e>, 2 };",
            Ok("<a{}>[1 2]</>"),
        ),
        (
            "declare function local:c() as element() { <e/>, <f/> };",
            Err("XPTY0004"),
        ),
        (
            "declare function local:c() as element()* { <e/>, 'x' };",
            Err("XPTY0004"),
        ),
        (
            "declare function local:c() as attribute()? { if ($one = 1) then <e/> else () };",
            Err("XPTY0004"),
        ),
        (
            "declare function local:c() as element(e)+ { $one ! <e/>, <e>{ $one }</e> };",
            Ok("<a{}><e{}></><e{}>[1]</></>"),
        ),
    ] {
        for call in [
            "local:c()",
            "for $i in $one return local:c()",
            "if ($one = 1) then ((), local:c()) else ()",
        ] {
            let q = format!("{PROLOG}{function} local:d(<a>{{ {call} }}</a>)");
            assert_eq!(
                run(&q),
                expected.map(str::to_owned).map_err(str::to_owned),
                "{q}"
            );
        }
    }
}

#[test]
fn calls_built_in_place_count_against_the_nesting_limit() {
    let limited = DynamicContext {
        max_call_depth: Some(10),
        ..DynamicContext::default()
    };
    for body in [
        "if ($n = 0) then <leaf/> else <n>{ local:c($n - 1) }</n>",
        "if ($n = 0) then () else (<n/>, local:c($n - 1))",
        "if ($n = 0) then <leaf/> else <n>{ let $f := local:c#1 return $f($n - 1) }</n>",
        "for $i in 1 to 1 return if ($n = 0) then <leaf/> else (# urdr:xpath1-compatibility no #) { local:c($n - 1) }",
    ] {
        for depth in 7..=12 {
            let mut answers = Vec::new();
            for result in ["", " as item()*"] {
                for frame in [
                    format!("<a>{{ local:c({depth}) }}</a>"),
                    format!("let $v := local:c({depth}) return <a>{{ $v }}</a>"),
                ] {
                    let q = format!(
                        "declare namespace urdr = 'urn:urdr';
                         declare function local:c($n){result} {{ {body} }}; count({frame}//*)"
                    );
                    answers.push(run_with(&q, &limited).map_err(|e| format!("{e} in {q}")));
                }
            }
            // A call of depth `depth` nests `depth + 1` calls.
            assert_eq!(answers[0].is_ok(), depth < 10, "{body} at {depth}");
            if depth >= 10 {
                assert!(
                    answers[0]
                        .as_ref()
                        .is_err_and(|e| e.starts_with("LIMT0002")),
                    "{:?}",
                    answers[0]
                );
            }
            for a in &answers {
                assert_eq!(
                    a.as_ref().ok(),
                    answers[0].as_ref().ok(),
                    "{body} at {depth}"
                );
                assert_eq!(a.is_err(), answers[0].is_err(), "{body} at {depth}");
            }
        }
    }
}

#[test]
fn nodes_a_call_builds_in_place_count_against_the_memory_limit() {
    let q = "declare function local:c($i) { <a b='{$i}'><c>{$i}</c></a> };
             count(<r>{ for $i in 1 to 200000 return local:c($i) }</r>/a)";
    assert_eq!(run(q), Ok("200000".to_owned()));
    let limited = DynamicContext {
        interrupt: Interrupt::with_memory_limit(None, None, Some(1 << 20)),
        ..DynamicContext::default()
    };
    assert_eq!(run_with(q, &limited), Err("LIMT0001".to_owned()));
}

#[test]
fn content_reached_through_a_call_is_not_built_apart() {
    // One tree for the result, not one more for each `a`. Trees other
    // tests make at the same time are counted too, so a count is only
    // ever too high: try a few times.
    let _counting = crate::counting_trees::begin();
    const N: u64 = 20_000;
    let trees = |functions: &str| {
        let q = format!(
            "declare namespace urdr = 'urn:urdr'; {functions} \
             count(<r>{{ for $i in 1 to {N} return local:c($i) }}</r>/*)"
        );
        (0..5)
            .map(|_| {
                let before = urdr_xdm::TreeId::allocated();
                assert_eq!(run(&q), Ok(N.to_string()), "{q}");
                urdr_xdm::TreeId::allocated() - before
            })
            .min()
            .unwrap()
    };
    for functions in [
        "declare function local:c($i) { <a b='{$i}'><c>{$i}</c></a> };",
        "declare function local:c($i as xs:integer) { if ($i gt 0) then <a>{ $i ! <d/> }</a> else () };",
        "declare function local:in($i) { <a/> };
         declare function local:c($i) { for $j in $i return local:in($j) };",
        "declare function local:in($i) { <c/> };
         declare function local:c($i) { <a>{ local:in($i) }</a> };",
        "declare function local:c($i) { (# urdr:construction preserve #) { ((), <a/>) } };",
        "declare function local:in($i) { <a b='{$i}'/> };
         declare function local:c($i) { let $f := local:in#1 return $f($i) };",
        "declare variable $table := map { 0: local:even#1, 1: local:odd#1 };
         declare function local:even($i) { <a/> };
         declare function local:odd($i) { <b>{$i}</b> };
         declare function local:c($i) { let $rule := $table($i mod 2) return $rule($i) };",
    ] {
        let fewest = trees(functions);
        assert!(
            fewest < N / 4,
            "{fewest} trees for {N} elements: {functions}"
        );
    }
    // With a declared result type, each result is a tree of its own,
    // and so is the result of an inline function.
    assert!(trees("declare function local:c($i) as element() { <a/> };") >= N);
    assert!(
        trees("declare function local:c($i) { let $f := function() { <a/> } return $f() };") >= N
    );
}

/// Modules for `fn:load-xquery-module`.
#[derive(Debug)]
struct Loaded(&'static str, &'static str);

impl urdr_xq_exec::ModuleSource for Loaded {
    fn resolve(&self, namespace: &str, _locations: &[String]) -> Vec<String> {
        if namespace == self.0 {
            vec![self.1.to_owned()]
        } else {
            Vec::new()
        }
    }
}

#[test]
fn a_function_of_a_module_loaded_at_run_time_is_called_as_before() {
    // The function item belongs to another program of the run, with
    // functions and variables of its own: it is not a function of the
    // query, whatever its number there.
    let loading = DynamicContext {
        modules: Some(std::sync::Arc::new(Loaded(
            "urn:m",
            "module namespace m = 'urn:m';
             declare variable $m:mark := 'm';
             declare function m:make($n) { <made n='{$n}'>{ $m:mark }</made>, m:more($n) };
             declare function m:more($n) { attribute late {$n}[$n = 0], <more/> };",
        ))),
        ..DynamicContext::default()
    };
    let q = |content: &str| {
        format!(
            "declare function local:first($n) {{ <wrong/> }};
             declare function local:second($n) {{ <wrong/> }};
             declare variable $make :=
               load-xquery-module('urn:m')('functions')(QName('urn:m', 'make'))(1);
             let $v := $make(1)
             return string-join(<a>{{ {content} }}</a>/(@*, node()) ! (name(), string()), ' ')"
        )
    };
    let expected = Ok("made m more ".to_owned());
    assert_eq!(run_with(&q("$make(1)"), &loading), expected);
    assert_eq!(run_with(&q("$v"), &loading), expected);
    assert_eq!(
        run_with(&q("for $i in 1 to 2 return $make($i)"), &loading),
        Ok("made m more  made m more ".to_owned())
    );
    assert_eq!(
        run_with(&q("local:first(1), $make(1)"), &loading),
        Ok("wrong  made m more ".to_owned())
    );
    // Its attribute comes after the element it made first.
    assert_eq!(
        run_with(&q("$make(0)"), &loading),
        Err("XQTY0024".to_owned())
    );
}

/// Library modules by namespace.
struct Libraries(Vec<(&'static str, &'static str)>);

impl ModuleResolver for Libraries {
    fn resolve(&self, namespace: &str, _locations: &[String]) -> Vec<String> {
        self.0
            .iter()
            .filter(|(ns, _)| *ns == namespace)
            .map(|(_, src)| (*src).to_owned())
            .collect()
    }
}

/// The error of `q`, which imports `libraries`: its code, the name of
/// the module it is marked as raised in, and the text its span covers
/// there.
fn placed_error(q: &str, libraries: &Libraries) -> (String, Option<String>, String) {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let program = analyze_program(q, &ctx, libraries).unwrap();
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
    let plan = lower_with(
        &program.main,
        &LowerOptions {
            libraries: &program.libraries,
            places: &places,
            schemas: &program.schemas,
            ..LowerOptions::default()
        },
    )
    .unwrap();
    let e: DynamicError = evaluate_to_sequence(&plan, &DynamicContext::default()).unwrap_err();
    let text = match e.module() {
        Some(place) => &*place.text,
        None => q,
    };
    (
        e.code.to_string(),
        e.module().map(|p| p.name.to_string()),
        text.get(e.span.start as usize..e.span.end as usize)
            .unwrap_or("?")
            .to_owned(),
    )
}

#[test]
fn errors_are_placed_in_the_module_they_were_placed_in_before() {
    const B: &str = "module namespace b = 'urn:b';
        declare function b:attribute() { attribute x {1} };
        declare function b:typed() as item()* { attribute x {1} };
        declare function b:fails() { <e>{ error() }</e> };
        declare function b:fails-typed() as item()* { <e>{ error() }</e> };";
    const A: &str = "module namespace a = 'urn:a';
        import module namespace b = 'urn:b';
        declare function a:in-place() { <a>{ <c/>, b:attribute() }</a> };
        declare function a:as-before() { <a>{ <c/>, b:typed() }</a> };
        declare function a:apart() { let $v := b:attribute() return <a>{ <c/>, $v }</a> };
        declare function a:fails() { <a>{ <c/>, b:fails() }</a> };
        declare function a:fails-typed() { <a>{ <c/>, b:fails-typed() }</a> };";
    let libraries = Libraries(vec![("urn:a", A), ("urn:b", B)]);
    let main = |body: &str| {
        format!("import module namespace a = 'urn:a'; import module namespace b = 'urn:b'; {body}")
    };
    // An attribute that module b's function makes cannot be added to the
    // element module a constructs: the error is a's, at a's enclosed
    // expression, however the call is run.
    let in_place = placed_error(&main("a:in-place()"), &libraries);
    assert_eq!(in_place.0, "XQTY0024");
    assert_eq!(in_place.1.as_deref(), Some("urn:a"));
    assert_eq!(in_place.2, "<c/>, b:attribute()");
    let as_before = placed_error(&main("a:as-before()"), &libraries);
    assert_eq!(
        (&as_before.0, &as_before.1),
        (&in_place.0, &in_place.1),
        "{as_before:?}"
    );
    assert_eq!(as_before.2, "<c/>, b:typed()");
    let apart = placed_error(&main("a:apart()"), &libraries);
    assert_eq!(
        (&apart.0, &apart.1),
        (&in_place.0, &in_place.1),
        "{apart:?}"
    );
    // The same for the main module's element: the error is in no library.
    for call in ["b:attribute()", "b:typed()"] {
        let e = placed_error(&main(&format!("<a>{{ <c/>, {call} }}</a>")), &libraries);
        assert_eq!(e, ("XQTY0024".to_owned(), None, format!("<c/>, {call}")));
    }
    // An error the function's own code raises is the function's module's.
    for call in ["a:fails()", "a:fails-typed()"] {
        let e = placed_error(&main(call), &libraries);
        assert_eq!(
            e,
            (
                "FOER0000".to_owned(),
                Some("urn:b".to_owned()),
                "error()".to_owned()
            ),
            "{call}"
        );
    }
}
