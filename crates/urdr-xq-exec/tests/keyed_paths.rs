//! Joins written with a path, such as `$d/p[@n = $k]` once for each
//! `$k`, are answered from a hash index of the path's nodes while what
//! the path reads stays the same, with the results and errors
//! step-by-step evaluation gives.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xdm::Item;
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, Interrupt, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn run_in(q: &str, dynamic: &DynamicContext) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap();
    let seq = evaluate_to_sequence(&plan, dynamic).map_err(|e| e.code_name().1.to_owned())?;
    let mut params = Params::for_method(Method::Text);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

fn run(q: &str) -> Result<String, String> {
    run_in(q, &DynamicContext::default())
}

/// Runs `q` twice: as written, with `{EQ}` an `=` an index may answer,
/// and with the same comparison wrapped so that every node is tested.
/// Both must agree; returns the result.
fn both(q: &str) -> Result<String, String> {
    let keyed = run(&q.replace("{EQ}", "@n = $k"));
    let plain = run(&q.replace("{EQ}", "not(not(@n = $k))"));
    assert_eq!(keyed, plain, "{q}");
    keyed
}

/// A document of `count` sections of `per` paragraphs each, numbered
/// `n` from 1 through the document, with `m` the number in its section.
fn sections(count: usize, per: usize) -> String {
    format!(
        "document {{ <r>{{ for $s in 1 to {count} return <s id='s{{$s}}'>{{
           for $i in 1 to {per} return <p n='{{($s - 1) * {per} + $i}}' m='{{$i}}'/> }}</s> }}</r> }}"
    )
}

#[test]
fn path_joins_stay_linear() {
    // Step by step, each of these compares 20 000 nodes with 20 000
    // values: four hundred million comparisons, which take minutes.
    let d = "let $d := document { <r>{ (1 to 20000) ! <p n='{.}'/> }</r> }/r";
    for join in [
        "for $p in $d/p return $d/p[@n = $p/@n]",
        "for $p in $d/p return $d/p[$p/@n = @n]",
        "for $p in $d/p return ($d/p)[@n = $p/@n]",
        "for $p in $d/p return $d/descendant::p[@n = $p/@n]",
        "for $p in $d/p return root($d)//p[@n = $p/@n]",
        "for $p in $d/p return $d/p[@n = $p/@n][@n]",
        "for $p in $d/p, $q in $d/p where $q/@n = $p/@n return $q",
        "for $p in $d/p, $q in $d/p where $p/@n = $q/@n return $q",
        "for $p in $d/p return (for $q in $d/p where $q/@n = $p/@n and $q/@n return $q)",
        "for $p in $d/p return $d/p/@n[. = $p/@n]",
        // Lookups that stop at the first match.
        "for $p in $d/p where exists($d/p[@n = $p/@n]) return $p",
        "for $p in $d/p where $d/p[@n = $p/@n] return $p",
        "for $p in $d/p return ($d/p[@n = $p/@n])[1]",
        "for $p in $d/p return ($d/p)[@n = $p/@n][1]",
        "$d ! (for $p in ./p return (./p[@n = $p/@n])[1])",
        "$d ! (for $p in ./p where exists(./p[@n = $p/@n]) return $p)",
        "for $p in $d/p return (for $q in $d/p return $q)[@n = $p/@n][1]",
    ] {
        assert_eq!(
            run(&format!("{d} return count({join})")).unwrap(),
            "20000",
            "{join}"
        );
    }
    // The same inside a function, which sees the caller's node each time.
    let q = format!(
        "declare function local:find($d, $k) {{ $d/p[@n = $k] }};
         {d} return count(for $p in $d/p return local:find($d, $p/@n))"
    );
    assert_eq!(run(&q).unwrap(), "20000");
    // From the context item.
    let tree = parse_tree(
        format!(
            "<r>{}</r>",
            (1..=20000)
                .map(|i| format!("<p n='{i}'/>"))
                .collect::<String>()
        )
        .as_bytes(),
        ParseOptions::default(),
    )
    .unwrap();
    let dynamic = DynamicContext {
        context_item: Some(Item::Node(tree.root_handle())),
        ..DynamicContext::default()
    };
    for join in [
        "for $p in /r/p return /r/p[@n = $p/@n]",
        "for $p in //p return //p[@n = $p/@n]",
        "for $p in r/p, $q in r/p where $q/@n = $p/@n return $q",
    ] {
        assert_eq!(
            run_in(&format!("count({join})"), &dynamic).unwrap(),
            "20000",
            "{join}"
        );
    }
}

#[test]
fn indexed_steps_give_what_step_by_step_gives() {
    let d = sections(5, 8);
    // Each lookup four times over, so that the index is built and used.
    let q = |lookup: &str| {
        both(&format!(
            "let $d := {d} return string-join(
               for $k in ('3', '12', 'x', '12', '40', '3', '12')
               return '[' || string-join({lookup} ! string(@n), ',') || ']', '')"
        ))
        .unwrap()
    };
    assert_eq!(q("$d/r/s/p[{EQ}]"), "[3][12][][12][40][3][12]");
    assert_eq!(q("$d//p[{EQ}]"), "[3][12][][12][40][3][12]");
    assert_eq!(q("($d//p)[{EQ}]"), "[3][12][][12][40][3][12]");
    // Several probe values, and several nodes for one value.
    let q2 = |lookup: &str| {
        both(&format!(
            "let $d := {d} return string-join(
               for $k in (('3', '2'), ('2', '2', '9'), ('8'))
               return '[' || string-join({lookup} ! string(@n), ',') || ']', '')"
        ))
        .unwrap()
    };
    assert_eq!(q2("$d//p[{EQ}]"), "[3][2][2][2][9][8]");
    // Nodes come in document order, each once, whatever the order the
    // step reaches them in.
    assert_eq!(
        both(&format!(
            "let $d := {d} return string-join(
               for $k in ('1', '2', '1', '2') return
                 '[' || string-join(($d//p, $d//p)/..[@id = 's' || $k]/p[1]/@n, ',') || ']', '')"
        ))
        .unwrap(),
        "[1][9][1][9]"
    );
    let rev = both(
        &format!(
            "let $d := {d} let $p := $d//p[@n = '20'] return string-join(
           for $k in ('18', '17', '18', '17', '21')
           return '[' || string-join($p/preceding-sibling::p[{{EQ}}]/@n, ',') || ']', '')"
        )
        .replace("{{EQ}}", "{EQ}"),
    );
    assert_eq!(rev.unwrap(), "[18][17][18][17][]");
}

#[test]
fn positions_count_within_each_context_node() {
    let d = sections(4, 6);
    let q = |lookup: &str| {
        run(&format!(
            "let $d := {d} return string-join(
               for $k in ('2', '8', '2', '8', '2')
               return '[' || string-join({lookup} ! string(@n), ',') || ']', '')"
        ))
        .unwrap()
    };
    // A key that reads the position is tested in each section.
    assert_eq!(
        q("$d/r/s/p[string(position()) = $k]"),
        "[2,8,14,20][][2,8,14,20][][2,8,14,20]"
    );
    assert_eq!(
        q("$d/r/s/p[string(last() + 2) = $k]"),
        "[][1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24][][1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24][]"
    );
    // Positional predicates before the indexed one keep their meaning.
    assert_eq!(
        q("$d/r/s/p[position() < 3][@m = $k]"),
        "[2,8,14,20][][2,8,14,20][][2,8,14,20]"
    );
    assert_eq!(q("$d/r/s/p[last()][@n = $k]"), "[][][][][]");
    assert_eq!(q("$d/r/s/p[2][@n = $k]"), "[2][8][2][8][2]");
    // One after it is not answered from an index of the whole step.
    assert_eq!(
        q("$d/r/s/p[@m = $k][1]"),
        "[2,8,14,20][][2,8,14,20][][2,8,14,20]"
    );
    assert_eq!(
        q("$d/r/s/p[@m = ('1', $k)][2]"),
        "[2,8,14,20][][2,8,14,20][][2,8,14,20]"
    );
    assert_eq!(
        q("$d/r/s/p[@m = ('1', $k)][last()]"),
        "[2,8,14,20][1,7,13,19][2,8,14,20][1,7,13,19][2,8,14,20]"
    );
    // Other predicates after it are applied to what the index finds.
    assert_eq!(q("$d/r/s/p[@m = $k][@n > 10]"), "[14,20][][14,20][][14,20]");
    assert_eq!(
        q("$d/r/s/p[@m = $k][not(@n = '14')][../@id != 's1']"),
        "[8,20][][8,20][][8,20]"
    );
    // In a filter, positions count through the whole input.
    assert_eq!(q("($d/r/s/p)[string(position()) = $k]"), "[2][8][2][8][2]");
}

#[test]
fn another_input_is_never_answered_from_the_last_one() {
    // The path reads `$d`, which changes and comes back.
    let q = format!(
        "let $a := {}, $b := {}, $e := document {{ <r/> }}
         return string-join(
           for $d in ($a, $a, $a, $b, $b, $b, $a, $b, $a, $a, $e, $e, $e, $b, $b)
           return count($d//p[@m = '3']), ',')",
        sections(4, 5),
        sections(7, 4)
    );
    assert_eq!(run(&q).unwrap(), "4,4,4,7,7,7,4,7,4,4,0,0,0,7,7");
    // The nodes found are those of the document asked.
    let q = format!(
        "let $a := {}, $b := {}
         return string-join(
           for $d in ($a, $a, $a, $b, $b, $b, $a, $a)
           return string(root(($d//p[@n = '17'])[1]) is $d), ',')",
        sections(4, 5),
        sections(7, 4)
    );
    assert_eq!(run(&q).unwrap(), "true,true,true,true,true,true,true,true");
    // The path reads the context item.
    let q = format!(
        "let $a := {}, $b := {}
         return string-join(($a, $a, $a, $b, $b, $b, $a, $a, $a) ! count(.//p[@m = '2']), ',')",
        sections(4, 5),
        sections(7, 4)
    );
    assert_eq!(run(&q).unwrap(), "4,4,4,7,7,7,4,4,4");
    // A sequence in a variable, a predicate before the indexed one that
    // reads a variable, and a variable holding a number.
    let q = format!(
        "let $d := {} let $x := $d//s[position() < 3], $y := $d//s[position() > 2]
         return string-join(
           for $s in (1, 1, 1, 2, 2, 2, 1, 1) let $in := if ($s = 1) then $x else $y
           return count($in/p[@m = '2']), ',')",
        sections(5, 5)
    );
    assert_eq!(run(&q).unwrap(), "2,2,2,3,3,3,2,2");
    let q = format!(
        "let $d := {} return string-join(
           for $min in ('3', '3', '3', '4', '4', '4', '3')
           return count($d//p[@m > $min][@m = ('4', '5')]), ',')",
        sections(8, 5)
    );
    assert_eq!(run(&q).unwrap(), "16,16,16,8,8,8,16");
    let q = format!(
        "let $d := {} return string-join(
           for $min in (3, 3, 3, 4, 4, 4, 3)
           return count($d//p[xs:integer(@m) > $min][@m = ('4', '5')]), ',')",
        sections(8, 5)
    );
    assert_eq!(run(&q).unwrap(), "16,16,16,8,8,8,16");
    // A function is called with one node, then another.
    let q = format!(
        "declare function local:find($d, $k) {{ $d//p[@m = $k] }};
         let $a := {}, $b := {}
         return string-join(
           for $d in ($a, $a, $a, $b, $b, $b, $a) return count(local:find($d, '1')), ',')",
        sections(4, 5),
        sections(7, 4)
    );
    assert_eq!(run(&q).unwrap(), "4,4,4,7,7,7,4");
}

#[test]
fn new_nodes_are_new_each_time() {
    // The input makes its nodes: every evaluation gives other nodes,
    // which an index of the first ones would hide.
    let made = "<r>{ (1 to 20) ! <p n='{.}'/> }</r>";
    for input in [
        format!("{made}/p[@n = '3']"),
        format!("({made}/p)[@n = '3']"),
        format!("{made}/p[@n = '3']/.."),
        "parse-xml('<r>' || string-join((1 to 20) ! ('<p n=\"' || . || '\"/>')) || '</r>')//p[@n = '3']"
            .to_owned(),
        "local:made()/p[@n = '3']".to_owned(),
        "local:made2()/p[@n = '3']".to_owned(),
    ] {
        let q = format!(
            "declare function local:made() {{ {made} }};
             declare function local:made2() {{ if (current-date() lt xs:date('1000-01-01')) then local:made3() else local:made() }};
             declare function local:made3() {{ local:made2() }};
             let $found := for $i in 1 to 5 return {input}
             return (count($found), count($found | ()))"
        );
        assert_eq!(run(&q).unwrap(), "5 5", "{input}");
    }
    // A variable keeps the nodes it was given.
    let q = format!(
        "let $r := {made} let $found := for $i in 1 to 5 return $r/p[@n = '3']
         return (count($found), count($found | ()))"
    );
    assert_eq!(run(&q).unwrap(), "5 1");
}

#[test]
fn errors_stay_where_they_were() {
    let d = sections(3, 10);
    // An item that is not a node on the left of `/`.
    let q = format!(
        "let $d := {d} let $in := ($d//s, 1)
         return for $i in 1 to 4 return $in/p[@n = '3']"
    );
    assert_eq!(run(&q).unwrap_err(), "XPTY0019");
    // An input that fails further on than the query reads is not an
    // error because an index would have read all of it.
    let q = format!(
        "let $d := {d}
         return string-join(for $i in 1 to 4 return (($d//p, error())[@n = '3'])[1]/@m, ',')"
    );
    assert_eq!(run(&q).unwrap(), "3,3,3,3");
    // A key that fails for one node fails only when it is computed.
    let q = format!(
        "let $d := {d}
         return string-join(for $i in 1 to 3 return count($d//p[exactly-one(@x) = ()]), ',')"
    );
    assert_eq!(run(&q).unwrap(), "0,0,0");
    let q = format!(
        "let $d := {d}
         return string-join(for $k in ('1', '1', '1') return count($d//p[exactly-one(@x) = $k]), ',')"
    );
    assert_eq!(run(&q).unwrap_err(), "FORG0005");
    // Values that are not strings compare by their types.
    let q = format!(
        "let $d := {d}
         return string-join(for $k in (3, 3.0, 3e0, 3) return count($d//p[@m = $k]), ',')"
    );
    assert_eq!(run(&q).unwrap(), "3,3,3,3");
    let q = format!(
        "let $d := {d}
         return string-join(for $k in ('3', '3', '3', '03') return count($d//p[number(@m) = $k]), ',')"
    );
    assert_eq!(run(&q).unwrap_err(), "XPTY0004");
}

#[test]
fn where_clauses_keep_their_meaning() {
    let d = sections(3, 10);
    let q = |flwor: &str| run(&format!("let $d := {d} return string-join({flwor}, ',')")).unwrap();
    // The clauses that see every item, or the empty sequence, keep the
    // condition in the `where`.
    assert_eq!(
        q("for $k in ('3', '3', '3') return for $p at $i in $d//p where $p/@m = $k return $i"),
        "3,13,23,3,13,23,3,13,23"
    );
    assert_eq!(
        q(
            "for $k in ('3', 'x', '3') return for $p allowing empty in $d//p[@m = '3'] where $p/@m = $k return count($p)"
        ),
        "1,1,1,1,1,1"
    );
    assert_eq!(
        q(
            "for $k in ('3', 'x', '3') return for $p allowing empty in $d//p[@m = 'x'] where $p/@m = $k return count($p)"
        ),
        ""
    );
    assert_eq!(
        run(&format!(
            "let $d := {d} return for $k in ('3', '3') return
               for $p as element(q) in $d//p where $p/@m = $k return $p"
        ))
        .unwrap_err(),
        "XPTY0004"
    );
    // The variable inside a step, a predicate or a function item keeps
    // its item, whatever the context item there.
    assert_eq!(
        q(
            "for $k in ('3', '3', '3') return for $p in $d//p where $d//s/p[@n = $p/@n]/@m = $k return $p/@n"
        ),
        "3,13,23,3,13,23,3,13,23"
    );
    assert_eq!(
        q(
            "for $k in ('3', '3', '3') return for $p in $d//p where $d//p[. is $p]/@m = $k return $p/@n"
        ),
        "3,13,23,3,13,23,3,13,23"
    );
    assert_eq!(
        q(
            "for $k in ('3', '3', '3') return for $p in $d//p where function() { $p/@m }() = $k return $p/@n"
        ),
        "3,13,23,3,13,23,3,13,23"
    );
    assert_eq!(
        q("for $k in ('3', '3', '3') return for $p in $d//p where (1 ! $p/@m) = $k return $p/@n"),
        "3,13,23,3,13,23,3,13,23"
    );
    // A condition that reads the context item of the whole expression.
    assert_eq!(
        q(
            "$d//s[2] ! (for $k in ('13', '13', '13') return for $p in p where $p/@n = $k and $p/.. is . return $p/@n)"
        ),
        "13,13,13"
    );
    assert_eq!(
        q(
            "$d//s[2] ! (for $k in (1, 2, 3) return for $p in $d//p where $p/@m = @id || 'x' return $p/@n)"
        ),
        ""
    );
    assert_eq!(
        q(
            "$d//s[2] ! (for $k in (1, 2, 3) return for $p in $d//p where $p/../@id = @id and $p/@m = '1' return $p/@n)"
        ),
        "11,11,11"
    );
    // The rest of an `and` still applies, and a failing condition still
    // fails.
    assert_eq!(
        q(
            "for $k in ('3', '3', '3') return for $p in $d//p where $p/@n > 10 and $p/@m = $k and $p/@n < 20 return $p/@n"
        ),
        "13,13,13"
    );
    assert_eq!(
        run(&format!(
            "let $d := {d} return for $k in ('3', '3', '3') return
               for $p in $d//p where $p/@m = $k and xs:integer($p/../@id) = 1 return $p/@n"
        ))
        .unwrap_err(),
        "FORG0001"
    );
    // Items that are not nodes.
    assert_eq!(
        q("for $k in (3, 3, 3) return for $i in 1 to 30 where $i mod 10 = $k return $i"),
        "3,13,23,3,13,23,3,13,23"
    );
    assert_eq!(
        q(
            "for $k in ('3', '3', '3') return for $i in (1 to 30) ! string(.) where $i = $k return $i"
        ),
        "3,3,3"
    );
}

#[test]
fn an_index_that_would_pass_the_memory_limit_is_not_built() {
    // The query streams its paths; keeping every node of one would take
    // it over its limit, so the nodes are tested step by step and the
    // query finishes.
    let q = "let $d := document { <r>{ (1 to 3000) ! <p n='{.}'/> }</r> }
             return sum(for $k in ('7', '8', '9', '10') return count($d//p[@n = $k]))";
    let free = run(q).unwrap();
    assert_eq!(free, "4");
    let mut least = None;
    for kb in [64, 128, 192, 256, 320, 384, 448, 512, 640, 768, 1024] {
        let dynamic = DynamicContext {
            interrupt: Interrupt::with_memory_limit(None, None, Some(kb << 10)),
            ..DynamicContext::default()
        };
        if let Ok(result) = run_in(q, &dynamic) {
            assert_eq!(result, free);
            least.get_or_insert(kb);
        }
    }
    // The limit the query needs is that of building the document, well
    // under what the document and an index of 3 000 nodes take.
    assert!(least.is_some());
}

#[test]
fn endless_inputs_still_stream() {
    // The inputs are far too long to keep, and the queries read only
    // their start. Running them again must not read them to the end to
    // build an index: the first key is a number, which no index holds.
    let q = "string-join(for $k in (5, 6, 7, 8) return string((1 to 1000000000)[. = $k][1]), ',')";
    assert_eq!(run(q).unwrap(), "5,6,7,8");
    let q = "string-join(for $k in (5, 6, 7, 8) return
               string((for $i in 1 to 1000000000 where $i = $k return $i)[1]), ',')";
    assert_eq!(run(q).unwrap(), "5,6,7,8");
    let q = "string-join(for $k in (5, 6, 7, 8) return
               string(((1 to 1000000000) ! (. * 2))[. = $k * 2][1]), ',')";
    assert_eq!(run(q).unwrap(), "10,12,14,16");
}

#[test]
fn lookups_that_stop_at_the_first_match_give_the_same() {
    // Each lookup reads its input only as far as its first match, so the
    // index comes late, after tries that find the input longer than
    // what has been read so far. Before, between and after them, the
    // results are those of testing node by node.
    let d = format!("let $d := {} return", sections(10, 40));
    let keys = "(3, 2, 7, 1, 30, 4, 90, 250, 400, 9, 399, 401, 1, 250, 0, 400, 5)";
    let expected = "3,2,7,1,30,4,10,10,40,9,39,,1,10,,40,5";
    for lookup in [
        "$d ! (./descendant::p[{EQ}])[1]",
        "$d ! (./descendant::p[@m][{EQ}][@n])[1]",
        "(for $x in $d/descendant::p return $x)[{EQ}][1]",
        "($d/descendant::p)[{EQ}][1]",
        "($d/descendant::p[{EQ}])[1]",
        "$d/r ! (./s/p[{EQ}])[1]",
    ] {
        let q = format!("{d} string-join(for $k in {keys} return string(({lookup})/@m), ',')");
        assert_eq!(both(&q).unwrap(), expected, "{lookup}");
    }
    let expected = "1,1,1,1,1,1,1,1,1,1,1,0,1,1,0,1,1";
    for lookup in [
        "$d ! exists(./descendant::p[{EQ}])",
        "exists((for $x in $d/descendant::p return $x)[{EQ}])",
        "exists($d/descendant::p[{EQ}])",
    ] {
        let q =
            format!("{d} string-join(for $k in {keys} return string(count(({lookup})[.])), ',')");
        assert_eq!(both(&q).unwrap(), expected, "{lookup}");
    }
    // A reverse axis is read from its far end.
    let q = format!(
        "{d} $d//p[@n = 400] ! string-join(
           for $k in {keys} return string((./preceding::p[{{EQ}}])[1]/@m), ',')"
    );
    assert_eq!(both(&q).unwrap(), "3,2,7,1,30,4,10,10,,9,39,,1,10,,,5");
    // The strings of a long input, of which each lookup reads a few.
    let q = "string-join(for $k in ('5', '6', '7', '8', '5', '90', '6') return
               (for $i in 1 to 1000000000 return string($i))[. = $k][1], ',')";
    assert_eq!(run(q).unwrap(), "5,6,7,8,5,90,6");
}

#[test]
fn a_site_that_settles_after_changing_inputs_gives_the_same() {
    // The path in the function starts from another section on every
    // call, then from one section thousands of times, then changes
    // again. While the input keeps changing the evaluator stops looking
    // at it on every run; when it settles, the index comes back. The
    // results are those of testing node by node throughout.
    let q = format!(
        "declare function local:find($s, $k) {{ $s/p[{{EQ}}] }};
         let $d := {}
         let $all := $d/r/s
         return string-join((
           for $r in 1 to 6, $s in $all return string(local:find($s, $r * 37)/@m),
           string(count(for $k in 1 to 3000 return local:find($all[2], $k))),
           for $k in (31, 45, 60, 61) return string(local:find($all[2], $k)/@m),
           for $r in 1 to 3, $s in $all return string(count(local:find($s, $r * 211))),
           string(count(for $k in 1 to 3000 return local:find($all[40], $k))),
           for $k in (1171, 1200, 1201) return string(local:find($all[40], $k)/@m)
         ), ',')",
        sections(40, 30)
    );
    let expected = [
        // 37, 74, 111, 148, 185 and 222 each lie in one section.
        (1..=6)
            .flat_map(|r| {
                (1..=40).map(move |s| {
                    let n = r * 37;
                    if (n - 1) / 30 + 1 == s {
                        ((n - 1) % 30 + 1).to_string()
                    } else {
                        String::new()
                    }
                })
            })
            .collect::<Vec<_>>()
            .join(","),
        "30,1,15,30,".to_owned(),
        (1..=3)
            .flat_map(|r| (1..=40).map(move |s| u8::from((r * 211 - 1) / 30 + 1 == s).to_string()))
            .collect::<Vec<_>>()
            .join(","),
        "30,1,30,".to_owned(),
    ]
    .join(",");
    assert_eq!(both(&q).unwrap(), expected);
}
