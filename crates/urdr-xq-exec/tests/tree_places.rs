//! A tree made where a query's work is divided gets a place in the query
//! (`urdr_xdm::place`, decision `query-cores`), and the order of trees
//! and the names `fn:generate-id` gives come from the places. Nothing
//! divides a query's work yet, so these tests enter the scopes
//! themselves, as a turn of a divided loop will: what a query builds
//! inside one must have a place, whatever kind of tree it is, and must be
//! ordered and named by it, the same at every run and whichever turn ran
//! first.

use urdr_xdm::{Item, Place, Sequence};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, VarName, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn run_with(q: &str, dc: &DynamicContext) -> Sequence {
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.update = true;
    let module = analyze_query(q, &ctx, &NoModules).unwrap_or_else(|e| panic!("{q}: {e:?}"));
    let plan = lower(&module).unwrap_or_else(|e| panic!("{q}: {e:?}"));
    evaluate_to_sequence(&plan, dc).unwrap_or_else(|e| panic!("{q}: {e:?}"))
}

fn run(q: &str) -> Sequence {
    run_with(q, &DynamicContext::default())
}

fn text(seq: &Sequence) -> String {
    serialize(seq, &Params::for_method(Method::Text)).unwrap()
}

/// The query `q` as turn `turn` of the divided work at `division` runs
/// it: on a thread of its own, in a scope under the turn's place.
fn in_turn(division: &Place, turn: u64, q: &'static str) -> Sequence {
    let under = division.then(turn);
    std::thread::spawn(move || {
        let _scope = Place::enter(&under);
        run(q).to_sent()
    })
    .join()
    .unwrap()
    .to_local()
}

/// The numbers of the place of each node in `seq`; a node without a
/// place gives an empty row.
fn places(seq: &Sequence) -> Vec<Vec<u64>> {
    seq.iter()
        .map(|item| match item {
            Item::Node(n) => n
                .tree()
                .place()
                .map(|place| place.numbers().to_vec())
                .unwrap_or_default(),
            other => panic!("not a node: {other:?}"),
        })
        .collect()
}

/// Every way a query makes a tree, each in a `let` of its own so that
/// each is a tree of its own.
const EVERY_KIND: &str = "
    let $element := <e a='1'><f/>text</e>
    let $document := document { <d/> }
    let $text := text { 'x' }
    let $attribute := attribute a { 1 }
    let $comment := comment { 'c' }
    let $pi := processing-instruction p { 'i' }
    let $namespace := namespace n { 'urn:n' }
    let $parsed := parse-xml('<p><q/></p>')
    let $fragment := parse-xml-fragment('<r/><s/>')
    let $copied := <outer>{ $element }</outer>/e
    let $computed := element c { attribute b { 2 }, <g/> }
    let $modified := copy $m := <m/> modify insert node <i/> into $m return $m
    let $preserved := (# urdr:construction preserve #) { <k>{ $element }</k> }
    return ($element, $document, $text, $attribute, $comment, $pi, $namespace,
            $parsed, $fragment, $copied, $computed, $modified, $preserved,
            $preserved/e, $element/@a)";

#[test]
fn a_tree_built_outside_any_scope_has_no_place() {
    for place in places(&run(EVERY_KIND)) {
        assert!(place.is_empty(), "{place:?}");
    }
    // And its name is the one it always had: `d`, the tree's number,
    // `n`, the node's.
    let id = text(&run("generate-id(<a/>)"));
    let (tree, node) = id[1..].split_once('n').unwrap();
    assert!(id.starts_with('d'), "{id}");
    assert!(
        tree.parse::<u64>().is_ok() && node.parse::<u64>().is_ok(),
        "{id}"
    );
}

#[test]
fn every_tree_built_in_a_scope_has_a_place_under_it() {
    let division = Place::new(&[1_000_000_007]);
    let built = in_turn(&division, 3, EVERY_KIND);
    let all = places(&built);
    assert_eq!(all.len(), 15);
    for place in &all {
        assert_eq!(place.len(), 3, "{place:?}");
        assert_eq!(place[..2], [1_000_000_007, 3], "{place:?}");
    }
    // The trees are counted in the order the query built them: every
    // `let` a later tree than the one before, and nodes of one tree
    // with one place.
    for pair in all[..13].windows(2) {
        assert!(pair[0] < pair[1], "{pair:?}");
    }
    assert_eq!(all[12], all[13]);
    assert_eq!(all[0], all[14]);
}

/// The names and the order of the nodes a turn builds depend on its
/// place only, so they are the same at every run.
#[test]
fn a_turn_names_and_orders_its_nodes_the_same_at_every_run() {
    let q = "let $a := <a><b/></a>
             let $c := <c/>
             let $d := parse-xml('<d/>')
             return (generate-id($a), generate-id($a/b), generate-id($c), generate-id($d/d),
                     $a << $c, $c << $d, $d << $a,
                     ($d | $c | $a/b | $a) ! (local-name(*[1]) || local-name()))";
    let division = Place::new(&[1_000_000_009]);
    // `b` is built into the tree of `a`, and takes a count all the same
    // (`a_node_built_in_place_takes_the_count_a_tree_of_its_own_would`).
    let once = text(&in_turn(&division, 4, q));
    assert_eq!(
        once,
        "d1000000009p4p0n0 d1000000009p4p0n1 d1000000009p4p2n0 d1000000009p4p3n1 \
         true true false ba b c d"
    );
    // Trees built meanwhile, here and on other threads, change nothing.
    let _other = run("(1 to 50) ! <x/>");
    assert_eq!(text(&in_turn(&division, 4, q)), once);
}

/// What the turns of a divided piece of work built is ordered by turn,
/// and stands between what was built before the work and after it,
/// whichever turn ran first.
#[test]
fn nodes_of_turns_are_in_the_order_of_the_turns() {
    let before = run("<before/>");
    let division = Place::for_division();
    // The last turn first.
    let third = in_turn(&division, 2, "(<t3a/>, <t3b/>)");
    let first = in_turn(&division, 0, "(<t1a/>, <t1b/>)");
    let second = in_turn(&division, 1, "(<t2a/>, <t2b/>)");
    let after = run("<after/>");
    let mut dc = DynamicContext::default();
    let all: Vec<Item> = [&after, &third, &second, &first, &before]
        .into_iter()
        .flat_map(|seq| seq.iter().cloned())
        .collect();
    dc.variables.insert(
        VarName {
            namespace: "".into(),
            local: "all".into(),
        },
        Sequence::from(all),
    );
    let declared = "declare variable $all external;";
    // Document order, which `/.` and a union put nodes in.
    assert_eq!(
        text(&run_with(
            &format!("{declared} ($all/.) ! local-name()"),
            &dc
        )),
        "before t1a t1b t2a t2b t3a t3b after"
    );
    assert_eq!(
        text(&run_with(
            &format!(
                "{declared} every $i in 1 to 7 satisfies
                   (($all | ())[$i] << ($all | ())[$i + 1]
                    and not(($all | ())[$i + 1] << ($all | ())[$i]))"
            ),
            &dc
        )),
        "true"
    );
    // The names differ, and say where each node was built.
    let ids = text(&run_with(
        &format!("{declared} ($all/.) ! generate-id()"),
        &dc,
    ));
    let ids: Vec<&str> = ids.split(' ').collect();
    let [n] = division.numbers() else {
        panic!("{division:?}")
    };
    assert_eq!(ids[1], format!("d{n}p0p0n0"));
    assert_eq!(ids[2], format!("d{n}p0p1n0"));
    assert_eq!(ids[5], format!("d{n}p2p0n0"));
    let distinct: std::collections::HashSet<&&str> = ids.iter().collect();
    assert_eq!(distinct.len(), 8);
}

/// The content of a constructor is built straight into the open node
/// where a copy would keep and inherit namespaces, and built apart and
/// copied where it would not. A turn of a divided loop will also run
/// either way, by whether it is its turn yet. So a constructor takes one
/// count when it begins, whether it makes a tree or builds in place, and
/// the trees made after it have the same places either way: here every
/// name `generate-id` gives, and how many the turn counted.
#[test]
fn a_node_built_in_place_takes_the_count_a_tree_of_its_own_would() {
    const BODY: &str = "
        declare function local:made($i) {
          <made n='{ $i }'>{ let $t := <t/> return generate-id($t) }</made>
        };
        declare function local:seen($n) { generate-id($n) };
        let $before := <before/>
        let $out := <out>{
          for $i in 1 to 3
          return (
            <a>{ let $t := <t/> return (generate-id($t), <b>{ generate-id(<c/>) }</b>) }</a>,
            text { generate-id(<in-text/>) },
            text { () },
            <h>{ (1 to $i) ! attribute { concat('k', .) } { generate-id(<in-attribute/>) } }</h>,
            comment { generate-id(<in-comment/>) },
            processing-instruction p { generate-id(<in-pi/>) },
            document { <d>{ generate-id(<in-document/>) }</d> },
            local:made($i),
            (if ($i = 2) then <two>{ local:seen(<x/>) }</two> else ()),
            $i ! <m>{ generate-id(<in-map/>) }</m>,
            generate-id(<loose/>)
          )
        }</out>
        let $after := <after/>
        return (generate-id($before), string-join($out//text() | $out//@* | $out//comment()
                | $out//processing-instruction(), ' '), generate-id($after))";
    let run_as = |prolog: &str, old: bool| {
        let q = format!("{prolog} {BODY}");
        let under = Place::new(&[1_000_000_033, 0]);
        std::thread::spawn(move || {
            let scope = Place::enter(&under);
            let dc = DynamicContext {
                old_evaluation: old,
                ..DynamicContext::default()
            };
            let out = text(&run_with(&q, &dc));
            (out, scope.counted())
        })
        .join()
        .unwrap()
    };
    let in_place = "declare copy-namespaces preserve, inherit;";
    let apart = "declare copy-namespaces no-preserve, inherit;";
    let (names, counted) = run_as(in_place, false);
    // Each of the names is there, and they are of this scope.
    assert!(names.starts_with("d1000000033p0p0n0 "), "{names}");
    assert_eq!(names.matches("d1000000033p0p").count(), 36, "{names}");
    assert_eq!(run_as(apart, false), (names.clone(), counted));
    // The same for the operators walked the old way.
    assert_eq!(run_as(in_place, true), (names.clone(), counted));
    assert_eq!(run_as(apart, true), (names, counted));
}
