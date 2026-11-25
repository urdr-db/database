//! Filters such as `$tracks[artist = $a]` that run again and again over
//! the same sequence are answered from a hash index of it, with the
//! results and errors item-by-item testing gives.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn run(q: &str) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap();
    let seq = evaluate_to_sequence(&plan, &DynamicContext::default())
        .map_err(|e| e.code_name().1.to_owned())?;
    let mut params = Params::for_method(Method::Text);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

/// Thirty tracks by five artists, as a global variable.
const TRACKS: &str = "declare variable $t := for $n in 1 to 30 return <track n='{$n}'>
    <artist>{('a', 'b', 'c', 'd', 'e')[($n mod 5) + 1]}</artist>
    <tag>{if ($n mod 2) then 'odd' else 'even'}</tag><tag>all</tag>
  </track>;";

#[test]
fn repeated_lookups_stay_linear() {
    // Item by item, this compares 20 000 keys with 20 000 values: four
    // hundred million comparisons, which take minutes.
    let q = "declare variable $s := (1 to 20000) ! <e><k>{.}</k></e>;
             count(for $i in 1 to 20000 return $s[k = string($i)])";
    assert_eq!(run(q).unwrap(), "20000");
    // The same through a local variable.
    let q = "let $s := (1 to 20000) ! <e><k>{.}</k></e>
             return count(for $i in 1 to 20000 return $s[string($i) = k])";
    assert_eq!(run(q).unwrap(), "20000");
    // The same through a function parameter, with and without a type:
    // the function gets the caller's sequence, not a copy of it.
    for ty in ["", " as element()*", " as item()+"] {
        let q = format!(
            "declare function local:find($s{ty}, $k) {{ $s[k = $k] }};
             let $s := (1 to 20000) ! <e><k>{{.}}</k></e>
             return count(for $i in 1 to 20000 return local:find($s, string($i)))"
        );
        assert_eq!(run(&q).unwrap(), "20000", "{ty}");
    }
}

#[test]
fn parameters_keep_their_types_and_conversions() {
    let f = "declare function local:f($s as element(e)*) { count($s) };";
    assert_eq!(
        run(&format!("{f} let $s := (<e/>, <e/>) return local:f($s)")).unwrap(),
        "2"
    );
    assert_eq!(
        run(&format!("{f} let $s := (<e/>, <x/>) return local:f($s)")).unwrap_err(),
        "XPTY0004"
    );
    // Atomic parameters still atomize and promote what they are given.
    let f = "declare function local:f($s as xs:double*) { sum($s) };";
    assert_eq!(
        run(&format!(
            "{f} let $s := (<e>1</e>, <e>2</e>) return local:f($s)"
        ))
        .unwrap(),
        "3"
    );
    let f = "declare variable $g := (1, 2, 3);
             declare function local:f($s as xs:decimal+) { $s instance of xs:integer+ };";
    assert_eq!(run(&format!("{f} local:f($g)")).unwrap(), "true");
}

#[test]
fn lookups_give_what_testing_each_item_gives() {
    let q = |body: &str| run(&format!("{TRACKS} {body}")).unwrap();
    // Each lookup three times: the first tests each item, the second
    // builds the index, the third uses it. All agree.
    let thrice = |lookup: &str| {
        q(&format!(
            "string-join(for $i in 1 to 3 return string-join({lookup}/@n, ','), ' | ')"
        ))
    };
    assert_eq!(
        thrice("$t[artist = 'b']"),
        "1,6,11,16,21,26 | 1,6,11,16,21,26 | 1,6,11,16,21,26"
    );
    // Several probe values: each item once, in input order.
    assert_eq!(
        thrice("$t[artist = ('c', 'a', 'c')][. << $t[10]]"),
        "2,5,7 | 2,5,7 | 2,5,7"
    );
    // Several keys for each item.
    assert_eq!(thrice("$t[tag = 'odd'][@n < 6]"), "1,3,5 | 1,3,5 | 1,3,5");
    assert_eq!(thrice("$t[tag = 'all'][@n < 4]"), "1,2,3 | 1,2,3 | 1,2,3");
    // Nothing to look for, or nothing found.
    assert_eq!(thrice("$t[artist = ()]"), " |  | ");
    assert_eq!(thrice("$t[artist = 'z']"), " |  | ");
    // A different probe each time, from the loop.
    assert_eq!(
        q("string-join(for $a in ('e', 'd', 'e') return count($t[artist = $a]), ',')"),
        "6,6,6"
    );
    // Positions and the context size work as keys.
    assert_eq!(thrice("$t[string(position()) = '7']"), "7 | 7 | 7");
    assert_eq!(
        thrice("$t[string(last() - 1) = string(@n)]"),
        "29 | 29 | 29"
    );
}

#[test]
fn values_other_than_strings_compare_by_their_types() {
    // Untyped keys compared with numbers are read as numbers: '01' = 1.
    let q = "declare variable $s := ('01', '1', '1.0', 'x', 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13)
               ! <e>{.}</e>;
             for $i in 1 to 3 return count($s[. = 1])";
    // `x` cannot be read as a number, which is an error.
    assert_eq!(run(q).unwrap_err(), "FORG0001");
    let q = "declare variable $s := ('01', '1', '1.0', 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14)
               ! <e>{.}</e>;
             string-join(for $i in 1 to 3 return count($s[. = $i]), ',')";
    assert_eq!(run(q).unwrap(), "3,1,1");
    // Numbers among the keys: comparing a string with a number is an
    // error, which no index hides.
    let q = "declare variable $s := (1 to 20) ! (if (. mod 2) then . else string(.));
             string-join(for $p in (3, 3, 3) return count($s[. = $p]), ',')";
    assert_eq!(run(q).unwrap_err(), "XPTY0004");
    let q = "declare variable $s := (1 to 20) ! (if (. mod 2) then . else string(.));
             string-join(for $p in ('4', '4', '4') return count($s[. = $p]), ',')";
    assert_eq!(run(q).unwrap_err(), "XPTY0004");
}

#[test]
fn collations_decide_what_is_equal() {
    let q = "declare default collation
               'http://www.w3.org/2013/collation/UCA?strength=primary';
             declare variable $s := (1 to 20) ! (if (. = 7) then 'ABC' else 'abc' || .);
             string-join(for $i in 1 to 3 return count($s[. = 'abc']), ',')";
    assert_eq!(run(q).unwrap(), "1,1,1");
}

#[test]
fn errors_stay_where_they_were() {
    // Item 20 has no single `k`. With nothing to compare it with, no key
    // is computed and nothing fails; with a value, every key is.
    let s = "declare variable $s := (1 to 30) ! <e>{if (. = 20) then () else <k>{.}</k>}</e>;";
    let q = format!("{s} for $i in 1 to 3 return $s[exactly-one(k) = ()]");
    assert_eq!(run(&q).unwrap(), "");
    let q = format!("{s} for $i in 1 to 3 return $s[exactly-one(k) = '1']");
    assert_eq!(run(&q).unwrap_err(), "FORG0005");
    let q = format!("{s} for $p in ((), (), '1') return $s[exactly-one(k) = $p]");
    assert_eq!(run(&q).unwrap_err(), "FORG0005");
}

#[test]
fn functions_called_from_keys_may_filter_again() {
    // The key calls a function whose filter is the one being indexed:
    // the inner filter tests items one by one meanwhile.
    let q = "declare variable $s := (1 to 20) ! string(.);
             declare function local:k($x) { if ($x = '1') then string(count($s[local:k(.) = ()])) else $x };
             string-join(for $i in ('2', '3', '2') return count($s[local:k(.) = $i]), ',')";
    assert_eq!(run(q).unwrap(), "1,1,1");
}
