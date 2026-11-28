//! `@* | * | text()`: a union of steps from the context node on the
//! attribute and child axes walks each axis once and sorts nothing.
//! The nodes and their order must be those of the union as it is
//! evaluated otherwise, so each union here is asked both ways: as it is
//! written, and with `[true()]` on each step, which is not such a union.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

const DOC: &str = r#"<?top t?><r xmlns:p="urn:p" x="1" p:x="2" y="3">one<a x="4"/><!--c--><b y="5">two<a/><?p d?></b><p:a p:y="6" x="7"/>three<?q e?><a><b/>four<!--d--></a></r><!--end-->"#;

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
    let mut params = Params::for_method(Method::Text);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

/// The two ways a query is run: its body as it is, and the body of a
/// declared function, which runs from its prepared steps. `{}` stands
/// for the expression, in which `$d` is the document.
const WAYS: [&str; 2] = [
    "declare namespace p = 'urn:p'; let $d := (/) return {}",
    "declare namespace p = 'urn:p'; declare function local:f($d) { {} }; local:f(/)",
];

/// Unions of steps, as lists of their steps.
const UNIONS: &[&[&str]] = &[
    &["@*", "*"],
    &["@*", "node()"],
    &["*", "text()"],
    &["@*", "*", "processing-instruction()", "comment()", "text()"],
    &["text()", "comment()", "*", "@*"],
    &["a", "b", "a"],
    &["@x", "@y"],
    &["@p:x", "b", "@*"],
    &["*", "*"],
    &["node()", "@*", "node()"],
    &["processing-instruction('p')", "comment()"],
    &["processing-instruction(q)", "p:a", "@p:*"],
    &["element(a)", "attribute(x)", "child::text()"],
    &["child::a", "attribute::x", "child::node()"],
    &["*:a", "p:*", "@*:x"],
    &["document-node()", "element()", "comment()"],
    &["zz", "@zz"],
];

#[test]
fn one_walk_gives_the_nodes_of_the_union_in_its_order() {
    for way in WAYS {
        for steps in UNIONS {
            let written = steps.join(" | ");
            let general = steps
                .iter()
                .map(|s| format!("{s}[true()]"))
                .collect::<Vec<_>>()
                .join(" | ");
            // From every node of the document, through a path and
            // through a simple map; nested on both sides too.
            for (u, g) in [
                (format!("$n/({written})"), format!("$n/({general})")),
                (format!("$n ! ({written})"), format!("$n ! ({general})")),
                (
                    format!("$n ! (({written}) | ({written}))"),
                    format!("$n ! (({general}) | ({general}))"),
                ),
            ] {
                let q = way.replace(
                    "{}",
                    &format!(
                        "for $n in ($d, $d//node(), $d//@*) \
                         let $u := {u}, $g := {g} \
                         return (count($u) = count($g) and \
                         (every $i in 1 to count($u) satisfies $u[$i] is $g[$i]), count($u))"
                    ),
                );
                let answer = run(&q).unwrap();
                assert!(!answer.contains("false"), "{written} in {way}: {answer}");
                assert!(answer.contains("true"), "{written} in {way}: {answer}");
            }
        }
    }
}

#[test]
fn the_nodes_come_in_document_order_once_each() {
    for way in WAYS {
        let names = |union: &str| {
            run(&way.replace(
                "{}",
                &format!(
                    "string-join($d/r ! ({union}) ! (if (. instance of attribute()) \
                     then '@' || name() else if (. instance of element()) then name() \
                     else if (. instance of text()) then 'text' \
                     else if (. instance of comment()) then 'comment' else '?' || name()), ' ')"
                ),
            ))
            .unwrap()
        };
        assert_eq!(
            names("text() | * | comment() | processing-instruction() | @*"),
            "@x @p:x @y text a comment b p:a text ?q a",
            "{way}"
        );
        assert_eq!(names("a | @y | a | @y"), "@y a a", "{way}");
        assert_eq!(names("b | a"), "a b a", "{way}");
        assert_eq!(names("zz | @zz"), "", "{way}");
    }
}

#[test]
fn a_union_of_steps_without_a_context_node_fails_as_its_steps_do() {
    assert_eq!(
        run("declare function local:f() { @* | * }; local:f()").unwrap_err(),
        run("declare function local:f() { @*[true()] | *[true()] }; local:f()").unwrap_err()
    );
    for way in WAYS {
        for focus in ["1", "'x'", "map {}"] {
            let [u, g] = ["@* | * | text()", "@*[true()] | *[true()] | text()[true()]"]
                .map(|union| run(&way.replace("{}", &format!("{focus} ! ({union})"))));
            assert_eq!(u, g, "{focus} in {way}");
            assert_eq!(u, Err("XPTY0020".to_owned()), "{focus} in {way}");
        }
    }
}
