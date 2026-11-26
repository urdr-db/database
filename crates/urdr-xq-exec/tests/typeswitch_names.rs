//! A `typeswitch` that begins with cases for single elements by name is
//! answered from a table of those names (`urdr_xq_plan::NamedCases`): it
//! gives what trying the cases in order gives.

use urdr_xdm::Item;
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::{Op, OpKind, lower};
use urdr_xq_syntax::{Language, Version};

fn plan(query: &str) -> Op {
    let context = StaticContext::new(Language::XQuery, Version::V3_1);
    lower(&analyze_query(query, &context, &NoModules).unwrap()).unwrap()
}

/// What `query` gives for the document `xml`, serialized.
fn run(query: &str, xml: &str) -> String {
    let tree = parse_tree(xml.as_bytes(), ParseOptions::default()).unwrap();
    let ctx = DynamicContext {
        context_item: Some(Item::Node(tree.root_handle())),
        ..DynamicContext::default()
    };
    let result = evaluate_to_sequence(&plan(query), &ctx).unwrap();
    let params = Params {
        omit_xml_declaration: true,
        ..Params::for_method(Method::Xml)
    };
    serialize(&result, &params).unwrap()
}

/// How many cases the table of the outermost typeswitch in `op` covers.
fn table(op: &Op) -> Option<usize> {
    let found = std::cell::Cell::new(None);
    urdr_xq_plan::any_operator(op, &|o| match &o.kind {
        OpKind::Typeswitch { named, .. } => {
            found.set(named.as_ref().map(|n| n.count));
            true
        }
        _ => false,
    });
    found.get()
}

const SOURCE: &str = "<r xmlns:p='urn:p'><a/><b/><c/><d/><p:a/><e/>t<!--c--><f x='1'/></r>";

/// A typeswitch over each node below `r`; `{}` is where the cases go.
fn over_each(cases: &str) -> String {
    format!(
        "declare namespace p = 'urn:p'; \
         string-join(for $n in /r/node() return (typeswitch ($n) {cases}), ' ')"
    )
}

#[test]
fn a_table_of_names_gives_what_the_cases_in_order_give() {
    // Six named cases, then cases the table does not cover.
    let named = "case element(a) return 'a' case element(b) return 'b' \
                 case element(p:a) return 'pa' case element(c) return 'c' \
                 case element(a) return 'second a' case element(d) return 'd'";
    let rest = "case element() return 'element' case text() return 'text' default return 'other'";
    let query = over_each(&format!("{named} {rest}"));
    assert_eq!(table(&plan(&query)), Some(6));
    assert_eq!(run(&query, SOURCE), "a b c d pa element text other element");
    // The same cases in a typeswitch too short for a table, joined by
    // hand: the first case that matches is the one that counts.
    let short = over_each(&format!(
        "case element(a) return 'a' case element(b) return 'b' \
         default return (typeswitch ($n) case element(p:a) return 'pa' case element(c) return 'c' \
         default return (typeswitch ($n) case element(d) return 'd' {rest}))"
    ));
    assert_eq!(table(&plan(&short)), None);
    assert_eq!(run(&short, SOURCE), run(&query, SOURCE));
}

#[test]
fn the_table_ends_at_the_first_case_that_is_not_one_named_element() {
    let four = "case element(a) return 'a' case element(b) return 'b' \
                case element(c) return 'c' case element(d) return 'd'";
    for (next, covered) in [
        // With the case for `a` that follows, which is never reached.
        ("case element(e) return 'e'", Some(6)),
        // Each of these matches more, or less, than one element of one
        // name, so the table stops before it.
        ("case element(e)? return 'e'", Some(4)),
        ("case element(e)* return 'e'", Some(4)),
        ("case element(e)+ return 'e'", Some(4)),
        ("case element(*) return 'e'", Some(4)),
        ("case element(e) | element(f) return 'e'", Some(4)),
        ("case element(e, xs:untyped) return 'e'", Some(4)),
        ("case attribute(e) return 'e'", Some(4)),
        ("case text() return 'e'", Some(4)),
    ] {
        let query = over_each(&format!(
            "{four} {next} case element(a) return 'late' default return '-'"
        ));
        assert_eq!(table(&plan(&query)), covered, "{next}");
    }
    // Fewer than four named cases are tried in order.
    let query =
        over_each("case element(a) return 'a' case element(b) return 'b' default return '-'");
    assert_eq!(table(&plan(&query)), None);
    // Cases after the table are still reached, in their order.
    let query = over_each(&format!(
        "{four} case element(a) | element(p:a) return 'any a' case element(e) | element(f) return 'e or f' \
         case element(e) return 'late' default return '-'"
    ));
    assert_eq!(run(&query, SOURCE), "a b c d any a e or f - - e or f");
}

#[test]
fn only_one_element_is_looked_up() {
    let four = "case element(a) return 'a' case element(b) return 'b' \
                case element(c) return 'c' case element(d) return 'd'";
    let ask = |operand: &str| {
        let query = format!(
            "typeswitch ({operand}) {four} case element()+ return 'elements' \
             case empty-sequence() return 'empty' case attribute(a) return 'attribute' \
             default return 'other'"
        );
        run(&query, "<r a='1'><a/><b/><a/></r>")
    };
    assert_eq!(ask("/r/b"), "b");
    assert_eq!(ask("/r/a[2]"), "a");
    // Two elements of a name, no item, an attribute of a name and an
    // atomic value are none of the named cases.
    assert_eq!(ask("/r/a"), "elements");
    assert_eq!(ask("/r/x"), "empty");
    assert_eq!(ask("/r/@a"), "attribute");
    assert_eq!(ask("'a'"), "other");
    assert_eq!(ask("/r"), "elements");
    // A constructed element is looked up like a parsed one.
    assert_eq!(ask("<c/>"), "c");
    assert_eq!(ask("element {'d'} {}"), "d");
}

#[test]
fn a_case_binds_its_variable_and_builds_into_the_element_around_it() {
    let query = over_each(
        "case $e as element(a) return local-name($e) case $e as element(b) return name($e) || '!' \
         case element(c) return 'c' case element(d) return 'd' \
         case $t as text() return string($t) default $o return string(count($o))",
    );
    assert_eq!(run(&query, SOURCE), "a b! c d 1 1 t 1 1");
    // The result of a case is content of the constructor the typeswitch
    // is in: nodes, attributes and strings as from any other expression.
    let query = "declare namespace p = 'urn:p'; \
        <out xmlns:q='urn:q'>{for $n in /r/* return (typeswitch ($n) \
           case element(a) return attribute a1 {'1'} case element(b) return <q:b>{$n/@*}</q:b> \
           case element(c) return ('c', 1) case element(d) return <d>{$n}</d> \
           case element(f) return <g>{$n/@x}</g> default return ())}</out>";
    assert_eq!(
        run(query, SOURCE),
        "<out xmlns:q=\"urn:q\" a1=\"1\"><q:b/>c 1<d><d xmlns:p=\"urn:p\"/></d><g x=\"1\"/></out>"
    );
}
