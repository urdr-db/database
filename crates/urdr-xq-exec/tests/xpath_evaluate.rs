//! `xpath:evaluate` (decision `xsl-evaluate`): XPath compiled while the
//! query runs, with the static context its options give.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

const PROLOG: &str = r#"
declare namespace xpath = "urn:urdr:xpath";
declare namespace f = "urn:f";
declare function f:twice($x) { 2 * $x };
declare function f:twice($x, $y) { 2 * ($x + $y) };
"#;

fn run(q: &str) -> Result<String, DynamicError> {
    let q = format!("{PROLOG}{q}");
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(&q, &ctx, &NoModules).unwrap()).map_err(DynamicError::from)?;
    let seq = evaluate_to_sequence(&plan, &DynamicContext::default())?;
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

fn value(q: &str) -> String {
    run(q).unwrap_or_else(|e| panic!("{q}: {e}"))
}

fn error(q: &str) -> String {
    match run(q) {
        Ok(v) => panic!("{q} returned {v}"),
        Err(e) => e.prefixed_code(),
    }
}

#[test]
fn evaluates_an_expression_with_variables() {
    assert_eq!(value("xpath:evaluate('1 + 2')"), "3");
    assert_eq!(
        value(
            "xpath:evaluate('$a * $Q{urn:x}b', map { 'variables': map { xs:QName('a'): 6, QName('urn:x', 'b'): 7 } })"
        ),
        "42"
    );
    // The same expression with other values, from the compiled plan.
    assert_eq!(
        value(
            "for $i in 1 to 3 return xpath:evaluate('$i * $i', map { 'variables': map { xs:QName('i'): $i } })"
        ),
        "1 4 9"
    );
}

#[test]
fn the_context_item_is_given_or_absent() {
    assert_eq!(
        value(
            "xpath:evaluate('b/@n || position() || last()', map { 'context-item': <a><b n='x'/></a> })"
        ),
        "x11"
    );
    assert_eq!(error("xpath:evaluate('.')"), "err:XPDY0002");
}

#[test]
fn names_resolve_in_the_given_namespaces() {
    assert_eq!(
        value(
            "xpath:evaluate('p:b/c', map { 'namespaces': map { 'p': 'urn:p', '': 'urn:d' }, 'context-item': <a><b xmlns='urn:p'><c xmlns='urn:d'>ok</c></b></a> })"
        ),
        "<c xmlns=\"urn:d\">ok</c>"
    );
    assert_eq!(
        value("xpath:evaluate('static-base-uri()', map { 'base-uri': 'http://example.com/a' })"),
        "http://example.com/a"
    );
}

#[test]
fn function_items_are_called_by_name() {
    let functions =
        "map { 'namespaces': map { 'g': 'urn:f' }, 'functions': (f:twice#1, f:twice#2) }";
    assert_eq!(
        value(&format!("xpath:evaluate('g:twice(4)', {functions})")),
        "8"
    );
    assert_eq!(
        value(&format!("xpath:evaluate('g:twice(1, 2)', {functions})")),
        "6"
    );
    assert_eq!(
        value(&format!(
            "xpath:evaluate('(1, 2) ! g:twice#1(.)', {functions})"
        )),
        "2 4"
    );
    // A function not given is not there.
    assert_eq!(error("xpath:evaluate('f:twice(4)')"), "err:XPST0081");
    assert_eq!(
        error("xpath:evaluate('g:twice(4)', map { 'namespaces': map { 'g': 'urn:f' } })"),
        "err:XPST0017"
    );
}

#[test]
fn function_lookup_asks_the_caller_for_what_it_does_not_find() {
    // The `function-lookup` option: a function of a name and an arity
    // that `fn:function-lookup` in the expression asks last.
    let more = "function($n, $a) { \
        if (local-name-from-QName($n) eq 'thrice' and $a eq 1) then function($x) { 3 * $x } \
        else if (local-name-from-QName($n) eq 'abs') then error(xs:QName('f:asked')) \
        else if (local-name-from-QName($n) eq 'two') then (abs#1, abs#1) \
        else () }";
    let options = format!("map {{ 'function-lookup': {more} }}");
    let lookup =
        |name: &str, arity: u32| format!("function-lookup(QName(\"urn:x\", \"{name}\"), {arity})");
    assert_eq!(
        value(&format!(
            "xpath:evaluate('{}(4)', {options})",
            lookup("thrice", 1)
        )),
        "12"
    );
    // What the caller does not have either is not found.
    assert_eq!(
        value(&format!(
            "xpath:evaluate('count(({}, {}))', {options})",
            lookup("thrice", 2),
            lookup("other", 1)
        )),
        "0"
    );
    // The functions the expression has are found first, without asking.
    assert_eq!(
        value(&format!(
            "xpath:evaluate('function-lookup(xs:QName(\"fn:abs\"), 1)(-2)', {options})"
        )),
        "2"
    );
    // Without the option nothing is asked.
    assert_eq!(
        value(&format!("xpath:evaluate('count({})')", lookup("thrice", 1))),
        "0"
    );
    // The option is for the expression's own lookups. A function of the
    // caller that looks a name up, called from the expression, runs in
    // the caller's program, which has no such option.
    assert_eq!(
        value(&format!(
            "declare function f:looks() {{ count({}) }}; \
             xpath:evaluate('(g:looks(), count({}))', \
               map {{ 'namespaces': map {{ 'g': 'urn:f' }}, 'functions': f:looks#0, \
                      'function-lookup': {more} }})",
            lookup("thrice", 1),
            lookup("thrice", 1)
        )),
        "0 1"
    );
    // An expression evaluated inside another has its own option.
    assert_eq!(
        value(&format!(
            "xpath:evaluate('xpath:evaluate(\"count({inner})\"), count({inner})', \
               map {{ 'namespaces': map {{ 'xpath': 'urn:urdr:xpath' }}, 'function-lookup': {more} }})",
            inner = "function-lookup(QName(''urn:x'', ''thrice''), 1)"
        )),
        "0 1"
    );
    // More than one function, and an option that is not such a function.
    assert_eq!(
        error(&format!(
            "xpath:evaluate('{}', {options})",
            lookup("two", 1)
        )),
        "err:XPTY0004"
    );
    assert_eq!(
        error("xpath:evaluate('1', map { 'function-lookup': abs#1 })"),
        "err:XPTY0004"
    );
    assert_eq!(
        error("xpath:evaluate('1', map { 'function-lookup': 'abs' })"),
        "err:XPTY0004"
    );
}

#[test]
fn static_errors_keep_their_codes() {
    assert_eq!(error("xpath:evaluate('1 +')"), "err:XPST0003");
    assert_eq!(error("xpath:evaluate('$v')"), "err:XPST0008");
    assert_eq!(error("xpath:evaluate('nope()')"), "err:XPST0017");
    // Options of the wrong type.
    assert_eq!(
        error("xpath:evaluate('1', map { 'variables': map { 'a': 1 } })"),
        "err:XPTY0004"
    );
}
