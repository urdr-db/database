//! A function item is a value, so a host can hand one to another run: the
//! result of one evaluation as a variable of the next (an XSLT static
//! variable is one), or what `fn:transform` returns with raw delivery. A
//! declared function is known to its item by its place in its program,
//! which means nothing in another run: there the call is refused
//! (`XPTY0004`) instead of running whichever function of the calling query
//! has that place. An inline function that needs nothing of its program
//! stays callable.

use std::sync::Arc;

use urdr_xdm::{AtomicValue, Item, Sequence, XdmMap};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{
    DynamicContext, DynamicError, Interrupt, Transformer, VarName, evaluate_to_sequence,
};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn name(local: &str) -> VarName {
    VarName {
        namespace: "".into(),
        local: local.into(),
    }
}

fn evaluate(q: &str, dc: &DynamicContext) -> Result<Sequence, DynamicError> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).unwrap();
    let plan = lower(&module).unwrap();
    evaluate_to_sequence(&plan, dc)
}

/// What the query `made` gives, in a run of its own.
fn made(made: &str) -> Sequence {
    evaluate(made, &DynamicContext::default()).unwrap()
}

/// The query `calling` in another run, with `$f` what `made` gave.
fn called(made_by: &str, calling: &str) -> Result<String, String> {
    let mut dc = DynamicContext::default();
    dc.variables.insert(name("f"), made(made_by));
    text(evaluate(
        &format!("declare variable $f external; {calling}"),
        &dc,
    ))
}

fn text(r: Result<Sequence, DynamicError>) -> Result<String, String> {
    match r {
        Ok(seq) => Ok(serialize(&seq, &Params::for_method(Method::Text)).unwrap()),
        Err(e) => Err(e.code.to_string()),
    }
}

fn ok(made_by: &str, calling: &str) -> String {
    called(made_by, calling).unwrap()
}

fn err(made_by: &str, calling: &str) -> String {
    called(made_by, calling).unwrap_err()
}

const G: &str = "declare function local:g($x) { $x + 1 }; ";

#[test]
fn a_declared_function_of_another_run_is_not_called() {
    // The calling query has no function at all, one in the same place
    // with as many parameters, and one with another number of them.
    let made_by = format!("{G}local:g#1");
    for calling in [
        "$f(1)",
        "declare function local:mine($x) { 'mine' }; $f(1)",
        "declare function local:mine($x, $y) { 'mine' }; $f(1)",
        "declare function local:mine($x) { 'mine' }; (local:mine(1), $f(1))",
        // Where a constructor builds what a call of a named reference
        // constructs in place.
        "<a>{ $f(1) }</a>",
        "declare function local:mine($x) { <mine/> }; <a>{ $f(1) }</a>",
        "declare function local:mine($x) { <mine/> }; \
         <a>{ for $i in 1 to 2 return (map { 1: $f })($i)($i) }</a>",
        // Through the functions that call a function.
        "for-each(1 to 2, $f)",
        "apply($f, [1])",
        "declare function local:mine($x) { 'mine' }; fold-left(1 to 2, 0, function($a, $b) { $f($b) })",
    ] {
        assert_eq!(err(&made_by, calling), "XPTY0004", "{calling}");
    }
    // Asking about it is no call.
    assert_eq!(
        ok(
            &made_by,
            "(function-arity($f), local-name-from-QName(function-name($f)), \
              $f instance of function(*))"
        ),
        "1 g true"
    );
}

#[test]
fn what_wraps_a_declared_function_of_another_run_is_not_called() {
    for made_by in [
        // A partial application.
        "declare function local:g($x, $y) { $x + $y }; local:g(?, 1)",
        // A coerced item.
        "declare function local:g($x) { $x + 1 }; \
         declare function local:k($f as function(item()*) as item()*) { $f }; local:k(local:g#1)",
        // In a map and in an array.
        "declare function local:g($x) { $x + 1 }; map { 'f': local:g#1 }?f",
        "declare function local:g($x) { $x + 1 }; [local:g#1]?1",
    ] {
        for calling in [
            "$f(1)",
            "declare function local:mine($x) { 'mine' }; $f(1)",
            "declare function local:mine($x) { 'mine' }; <a>{ $f(1) }</a>",
        ] {
            assert_eq!(err(made_by, calling), "XPTY0004", "{made_by} / {calling}");
        }
    }
}

#[test]
fn an_inline_function_that_needs_nothing_of_its_program_is_called() {
    let mine = "declare function local:mine($x) { 'mine' }; declare variable $v := 100; ";
    for (made_by, calling, answer) in [
        ("function($x) { $x + 1 }", "$f(1)", "2"),
        // What it closed over comes with it.
        ("let $n := 5 return function($x) { $x + $n }", "$f(1)", "6"),
        (
            "for $n in (10, 20) return function($x) { $x + $n }",
            "$f ! .(1)",
            "11 21",
        ),
        // A function it makes is the calling run's.
        ("function($x) { function($y) { $x + $y } }", "$f(1)(2)", "3"),
        // Built-in functions, by name and by reference, and typed
        // parameters and results.
        (
            "function($x as xs:integer) as xs:string { string-join(for-each(1 to $x, string#1), '-') }",
            "$f(3)",
            "1-2-3",
        ),
        // Wrapped.
        ("(function($x, $y) { $x + $y })(?, 1)", "$f(1)", "2"),
        // A declared function of its own program in the same query is
        // no reason against it: only what the function itself uses.
        (
            "declare function local:g($x) { $x }; function($x) { $x + 1 }",
            "$f(1)",
            "2",
        ),
        // Inside a constructor, more than once.
        (
            "function($x) { <b n='{$x}'/> }",
            "<a>{ (1 to 3) ! $f(.) }</a>/b/@n ! string()",
            "1 2 3",
        ),
    ] {
        assert_eq!(ok(made_by, calling), answer, "{made_by} / {calling}");
        // The calling query's own functions and variables change nothing.
        assert_eq!(
            ok(made_by, &format!("{mine}{calling}")),
            answer,
            "{made_by} / {calling}"
        );
    }
}

#[test]
fn an_inline_function_that_needs_its_program_is_not_called() {
    for made_by in [
        // It calls a declared function,
        "declare function local:g($x) { $x + 1 }; function($x) { local:g($x) }",
        // refers to one,
        "declare function local:g($x) { $x + 1 }; function($x) { local:g#1 }",
        "declare function local:g($x) { $x + 1 }; function($x) { for-each($x, local:g#1) }",
        // reads a variable the program gives a value,
        "declare variable $v := 5; function($x) { $x + $v }",
        "declare variable $v external := 5; function($x) { $x + $v }",
        // or a function inside it does, wherever it stands.
        "declare function local:g($x) { $x + 1 }; function($x) { function($y) { local:g($y) } }",
        "declare function local:g($x) { $x + 1 }; \
         function($x) { if ($x = 1) then 1 else (for $i in 1 to 2 return <a>{ local:g($i) }</a>) }",
        "declare variable $v := 5; function($x) { [1, map { 1: $v }] }",
        // Wrapped.
        "declare function local:g($x) { $x + 1 }; (function($x, $y) { local:g($x) })(?, 1)",
    ] {
        for calling in [
            "$f(1)",
            // The calling query's own function in that place, and its own
            // variable of that name.
            "declare function local:mine($x) { 'mine' }; declare variable $v := 100; $f(1)",
            "<a>{ $f(1) }</a>",
        ] {
            assert_eq!(err(made_by, calling), "XPTY0004", "{made_by} / {calling}");
        }
        // More than once: the answer is kept with the item.
        assert_eq!(
            ok(
                made_by,
                "for $i in 1 to 3 return try { $f(1) } catch err:XPTY0004 { 'no' }"
            ),
            "no no no"
        );
    }
}

/// A variable the host supplies is the host's: the function reads it by
/// its name in the run that calls it, as a stylesheet's static inline
/// function reads another static variable.
#[test]
fn an_inline_function_reads_the_variables_of_the_host_where_it_is_called() {
    let integer = |i| Sequence::one(Item::Atomic(AtomicValue::integer(i)));
    let mut first = DynamicContext::default();
    first.variables.insert(name("a"), integer(10));
    let f = evaluate(
        "declare variable $a external; function($x) { $x + $a }",
        &first,
    )
    .unwrap();

    let mut second = DynamicContext::default();
    second.variables.insert(name("f"), f.clone());
    second.variables.insert(name("a"), integer(10));
    assert_eq!(
        text(evaluate("declare variable $f external; $f(1)", &second)),
        Ok("11".into())
    );
    // Where the host of the calling run gives none, there is none.
    let mut third = DynamicContext::default();
    third.variables.insert(name("f"), f);
    assert_eq!(
        text(evaluate("declare variable $f external; $f(1)", &third)),
        Err("XPDY0002".into())
    );
}

/// An error of a function of another run is an error of the call: its
/// own place is one in the text of the query that made it.
#[test]
fn an_error_of_an_inline_function_of_another_run_is_placed_at_the_call() {
    let padding = " ".repeat(500);
    let f = made(&format!("function($x) {{ {padding} xs:integer('no') }}"));
    let mut dc = DynamicContext::default();
    dc.variables.insert(name("f"), f);
    let calling = "declare variable $f external; (1, $f(1))";
    let e = evaluate(calling, &dc).unwrap_err();
    assert_eq!(e.code, "FORG0001");
    let at = calling.find("$f(1)").unwrap();
    assert!(
        (at..calling.len()).contains(&(e.span.start as usize)),
        "{:?} in {calling}",
        e.span
    );
}

/// Within one run nothing changes: function items go between the query,
/// the functions that call functions and the values of variables.
#[test]
fn function_items_of_the_run_are_called() {
    assert_eq!(
        text(evaluate(
            "declare function local:g($x) { $x + 1 };
             declare variable $v := 5;
             declare variable $h := function($x) { local:g($x) + $v };
             let $fs := (local:g#1, $h, local:g(?), function($x) { $h($x) })
             return (for $f in $fs return $f(1), <a>{ $fs ! .(1) }</a>/string())",
            &DynamicContext::default()
        )),
        Ok("2 7 2 7 2 7 2 7".into())
    );
}

/// `fn:transform` with raw delivery gives the calling query what the
/// stylesheet's run made.
#[derive(Debug)]
struct Raw(&'static str);

impl Transformer for Raw {
    fn transform(
        &self,
        _options: &XdmMap,
        _base_uri: Option<&str>,
        _interrupt: &Interrupt,
    ) -> Result<XdmMap, DynamicError> {
        let mut result = XdmMap::new();
        result.insert(AtomicValue::string("output"), made(self.0));
        Ok(result)
    }
}

#[test]
fn what_a_transformation_returns_is_of_another_run() {
    let run = |made_by: &'static str, calling: &str| {
        let dc = DynamicContext {
            transformer: Some(Arc::new(Raw(made_by))),
            ..DynamicContext::default()
        };
        text(evaluate(calling, &dc))
    };
    let calling = "declare function local:mine($x) { 'mine' }; \
                   transform(map { 'delivery-format': 'raw' })?output(1)";
    assert_eq!(
        run(
            "declare function local:g($x) { $x + 1 }; local:g#1",
            calling
        ),
        Err("XPTY0004".into())
    );
    assert_eq!(run("function($x) { $x + 1 }", calling), Ok("2".into()));
    // `post-process` is called in the calling run, with its own function.
    assert_eq!(
        run(
            "function($x) { $x + 1 }",
            "declare function local:mine($k, $v) { $v(1) + 10 }; \
             transform(map { 'post-process': local:mine#2 })?output"
        ),
        Ok("12".into())
    );
}
