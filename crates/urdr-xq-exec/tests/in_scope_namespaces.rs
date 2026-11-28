//! `urdr:in-scope-namespaces`: the namespace nodes `xsl:copy` gives the
//! copy of an element, in the order the element declares them.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

const DOC: &str = r#"<r xmlns:z="urn:z" xmlns="urn:d" xmlns:b="urn:b" xml:lang="en"><x xmlns:a="urn:a" xmlns:b="urn:b2"><y xmlns=""/></x></r>"#;

fn run(q: &str) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap();
    let doc = parse_tree(DOC.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle();
    let dc = DynamicContext {
        context_item: Some(doc.into()),
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc).map_err(|e| e.code.to_string())?;
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

#[test]
fn namespaces_come_in_the_order_they_are_declared() {
    // The element's own declarations as written; `xml` is left out.
    assert_eq!(
        run("urdr:in-scope-namespaces(/*) ! (name() || '=' || string())").unwrap(),
        "z=urn:z =urn:d b=urn:b"
    );
    // Nearer declarations first, then the ancestors' that still hold.
    assert_eq!(
        run("urdr:in-scope-namespaces(/*/*) ! (name() || '=' || string())").unwrap(),
        "a=urn:a b=urn:b2 z=urn:z =urn:d"
    );
    // An undeclared default namespace is not in scope.
    assert_eq!(
        run("urdr:in-scope-namespaces(//*:y) ! name()").unwrap(),
        "a b z"
    );
    assert_eq!(run("count(urdr:in-scope-namespaces(<e/>))").unwrap(), "0");
}

#[test]
fn a_copy_declares_what_the_original_does() {
    // The constructor binds the namespace of the element's name first.
    assert_eq!(
        run("element { node-name(/*) } { urdr:in-scope-namespaces(/*), /*/@* }").unwrap(),
        r#"<r xmlns="urn:d" xmlns:z="urn:z" xmlns:b="urn:b" xml:lang="en"/>"#
    );
    // They are namespace nodes of the element, as on the namespace axis.
    assert_eq!(
        run("urdr:in-scope-namespaces(/*) ! (. instance of namespace-node() and .. is /*)")
            .unwrap(),
        "true true true"
    );
}

#[test]
fn the_argument_is_one_element() {
    assert!(run("urdr:in-scope-namespaces(/)").is_err());
    assert!(run("urdr:in-scope-namespaces(())").is_err());
    assert!(run("urdr:in-scope-namespaces((/*, /*/*))").is_err());
}

/// The two ways a query is run: its body as it is, and the body of a
/// declared function, which runs from its prepared steps. `{}` stands
/// for the expression, in which `$d` is the document.
const WAYS: [&str; 2] = [
    "let $d := (/) return {}",
    "declare function local:f($d) { {} }; local:f(/)",
];

/// What `content` gives with the call written where `{}` stands, which
/// an element constructor takes straight from the element, and with the
/// function's value read from a variable, which is a namespace node for
/// each binding.
fn both(way: &str, content: &str, element: &str) -> [Result<String, String>; 2] {
    let call = format!("urdr:in-scope-namespaces({element})");
    let direct = content.replace("{}", &call);
    // The variable is read twice, so that it is a value however the
    // query is planned.
    let held = format!(
        "let $n := {call} return (count($n)[. lt 0], {})",
        content.replace("{}", "$n")
    );
    [direct, held].map(|q| run(&way.replace("{}", &q)))
}

#[test]
fn bindings_taken_from_the_element_are_what_its_namespace_nodes_give() {
    let mut built = 0;
    for way in WAYS {
        for element in [
            "$d/*",
            "$d/*/*",
            "$d//*:y",
            "<e/>",
            "<p:e xmlns:p='urn:p' xmlns:q='urn:q'/>",
            "<p:e xmlns:p='urn:p' xmlns='urn:q'/>",
        ] {
            for content in [
                "<e>{{}}</e>",
                "<e>{{}, $d/*/@*, <c/>}</e>",
                "<e a='1'>{{}}<c/></e>",
                "element { node-name($d/*) } { {}, $d/*/@* }",
                "element { node-name($d/*/*) } { {} }",
                "element e { {}, {} }",
                "element e { namespace z { 'urn:z' }, {}, 'x' }",
                "<e>{urdr:attributes-first(({}, attribute a { 1 }, <c/>))}</e>",
                "<e>{urdr:attributes-first((attribute a { 1 }, {}, attribute a { 2 }, 'x', <c/>))}</e>",
                "<r>{let $e := element { node-name($d/*) } {{}} return for $p in in-scope-prefixes($e) \
                 order by $p return ($p || '=' || namespace-uri-for-prefix($p, $e))}</r>",
                "<r>{for $x in $d//* return element { node-name($x) } { {} }}</r>",
                "<r>{1, <e>{2, <f>{{}}</f>, 3}</e>, 4}</r>",
                "document { <e>{{}}</e> }",
            ] {
                let [direct, held] = both(way, content, element);
                assert_eq!(direct, held, "{content} with {element} in {way}");
                built += usize::from(direct.is_ok());
            }
        }
    }
    // Where the element's name or another binding conflicts, both ways
    // fail alike; most of the cases build an element.
    assert!(built >= 80, "{built} cases built an element");
}

#[test]
fn bindings_taken_from_the_element_fail_as_its_namespace_nodes_do() {
    for way in WAYS {
        for (content, element, code) in [
            // After other content of the element.
            ("<e>{'x', {}}</e>", "$d//*:y", "XQTY0024"),
            ("<e><c/>{{}}</e>", "$d//*:y", "XQTY0024"),
            (
                "<e>{urdr:attributes-first(('x', {}))}</e>",
                "$d//*:y",
                "XQTY0024",
            ),
            // In a document node.
            ("document { {} }", "$d//*:y", "XPTY0004"),
            ("<e>{document { {} }}</e>", "$d//*:y", "XPTY0004"),
            // A prefix bound to two namespaces on one element.
            ("<e xmlns:b='urn:other'>{{}}</e>", "$d//*:y", "XQDY0102"),
            ("<b:e xmlns:b='urn:other'>{{}}</b:e>", "$d//*:y", "XQDY0102"),
            (
                "element e { namespace z { 'urn:other' }, {} }",
                "$d//*:y",
                "XQDY0102",
            ),
            // A default namespace on an element in no namespace.
            ("element e { {} }", "$d/*", "XQDY0102"),
            // Not one element.
            ("<e>{{}}</e>", "$d", "XPTY0004"),
            ("<e>{{}}</e>", "()", "XPTY0004"),
            ("<e>{{}}</e>", "($d/*, $d/*/*)", "XPTY0004"),
            ("<e>{{}}</e>", "'x'", "XPTY0004"),
        ] {
            let [direct, held] = both(way, content, element);
            assert_eq!(direct, held, "{content} with {element} in {way}");
            assert_eq!(
                direct,
                Err(code.to_owned()),
                "{content} with {element} in {way}"
            );
        }
    }
}

#[test]
fn bindings_taken_from_the_element_make_no_namespace_nodes() {
    // One tree for each `e`, and none for the namespace nodes of the
    // element it copies. Trees other tests make at the same time are
    // counted too, so a count is only ever too high: try a few times.
    let _counting = crate::counting_trees::begin();
    const N: u64 = 5_000;
    let trees = |way: &str, content: &str| {
        let q = way.replace(
            "{}",
            &format!("count(for $i in 1 to {N} return <e>{{{content}}}</e>)"),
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
    for way in WAYS {
        let direct = trees(way, "urdr:in-scope-namespaces($d//*:y)");
        assert!(
            direct < N + N / 4,
            "{direct} trees for {N} elements in {way}"
        );
        let held = trees(
            way,
            "let $n := urdr:in-scope-namespaces($d//*:y) return ($n, count($n)[. lt 0])",
        );
        assert!(held >= 2 * N, "{held} trees for {N} elements in {way}");
    }
}
