//! `urdr:group-by` and `urdr:group-adjacent`: the groups of
//! `xsl:for-each-group` (XSLT 3.0, section 19.1), found from the
//! population and the grouping keys of each of its items: one array, or
//! one atomic value for an item with that key alone.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn run(q: &str) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap();
    let seq =
        evaluate_to_sequence(&plan, &DynamicContext::default()).map_err(|e| e.code.to_string())?;
    let mut params = Params::for_method(Method::Text);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

/// The groups of `function` written as `key:items`, with `|` between
/// them, `+` between the values of a key and `,` between items.
fn groups(function: &str, items: &str, keys: &str) -> Result<String, String> {
    run(&format!(
        "string-join(
           for $g in urdr:{function}({items}, {keys})
           return concat(string-join($g?1 ! string(.), '+'), ':', string-join($g?2 ! string(.), ',')),
           '|')"
    ))
}

#[test]
fn group_by_puts_an_item_in_the_group_of_each_of_its_keys() {
    assert_eq!(
        groups("group-by", "1 to 6", "(1 to 6) ! [. mod 3]").unwrap(),
        "1:1,4|2:2,5|0:3,6"
    );
    // Groups come in the order of their first items, items in population
    // order; an item with several keys is in several groups, and with a
    // key twice in that group once; an item with no key is in none.
    assert_eq!(
        groups(
            "group-by",
            "('a', 'b', 'c', 'd')",
            "(['x', 'y'], ['y', 'y'], [], ['z', 'x'])"
        )
        .unwrap(),
        "x:a,d|y:a,b|z:d"
    );
    // The members of an item's array are all its keys.
    assert_eq!(
        groups(
            "group-by",
            "('a', 'b')",
            "(['x', ('y', 'z')], [('z', 'x')])"
        )
        .unwrap(),
        "x:a,b|y:a|z:a,b"
    );
    assert_eq!(groups("group-by", "()", "()").unwrap(), "");
    // Each group is an array of its key and its items.
    assert_eq!(
        run("urdr:group-by((<a/>, <b/>), (['k'], ['k'])) ! (array:size(.), count(?2), ?2[2] instance of element(b))")
            .unwrap(),
        "2 2 true"
    );
}

#[test]
fn group_by_compares_keys_as_distinct_values_does() {
    // Numbers by value across types, with the first key kept as it is.
    assert_eq!(
        groups(
            "group-by",
            "1 to 5",
            "([1], [1.0], [1e0], [xs:float(1)], [2])"
        )
        .unwrap(),
        "1:1,2,3,4|2:5"
    );
    assert_eq!(
        run("urdr:group-by((1, 2), ([1.0], [1]))?1 instance of xs:decimal").unwrap(),
        "true"
    );
    // A decimal and a double are compared as doubles, so 1.1 is one key
    // though as map keys the two differ; whichever comes first.
    for keys in [
        "([1.1], [1.1e0], [1.1], [1.1e0], [1.2])",
        "([1.1e0], [1.1], [1.1], [1.1e0], [1.2])",
    ] {
        assert_eq!(
            groups("group-by", "1 to 5", keys).unwrap(),
            "1.1:1,2,3,4|1.2:5",
            "{keys}"
        );
    }
    // NaN is one key; strings and numbers never meet.
    assert_eq!(
        groups(
            "group-by",
            "1 to 5",
            "([xs:double('NaN')], ['1'], [xs:float('NaN')], [1], ['NaN'])"
        )
        .unwrap(),
        "NaN:1,3|1:2|1:4|NaN:5"
    );
    // Untyped values are strings, as keys and in the result; a URI
    // equals the string.
    assert_eq!(
        groups(
            "group-by",
            "1 to 4",
            "([xs:untypedAtomic('a')], ['a'], [xs:anyURI('a')], [<e>a</e>])"
        )
        .unwrap(),
        "a:1,2,3,4"
    );
    assert_eq!(
        run("urdr:group-by(1, [xs:untypedAtomic('a')])?1 instance of xs:string").unwrap(),
        "true"
    );
    // A date without a timezone takes the implicit one.
    assert_eq!(
        run("let $d := xs:date('2026-01-01'),
                 $z := adjust-date-to-timezone($d, implicit-timezone())
             return count(urdr:group-by(1 to 3, ([$d], [$z], [xs:date('2026-01-02')])))")
        .unwrap(),
        "2"
    );
    assert_eq!(
        groups(
            "group-by",
            "1 to 4",
            "([true()], [xs:QName('a')], [true()], [xs:QName('a')])"
        )
        .unwrap(),
        "true:1,3|a:2,4"
    );
}

#[test]
fn group_adjacent_groups_runs_of_equal_keys() {
    assert_eq!(
        groups(
            "group-adjacent",
            "1 to 7",
            "(['a'], ['a'], ['b'], ['a'], [1], [1.0], [xs:untypedAtomic('1')])"
        )
        .unwrap(),
        "a:1,2|b:3|a:4|1:5,6|1:7"
    );
    // A key of several values (a composite key) is compared as a whole.
    assert_eq!(
        groups(
            "group-adjacent",
            "1 to 5",
            "([(1, 'a')], [(1, 'a')], [(1, 'b')], [1], [()])"
        )
        .unwrap(),
        "1+a:1,2|1+b:3|1:4|:5"
    );
    assert_eq!(
        groups(
            "group-adjacent",
            "1 to 3",
            "([xs:double('NaN')], [xs:double('NaN')], [0])"
        )
        .unwrap(),
        "NaN:1,2|0:3"
    );
    assert_eq!(groups("group-adjacent", "()", "()").unwrap(), "");
    // The key is the first item's, as it is.
    assert_eq!(
        run("urdr:group-adjacent(1 to 2, ([xs:untypedAtomic('a')], ['a'])) ! (count(?2), ?1 instance of xs:untypedAtomic)").unwrap(),
        "2 true"
    );
}

#[test]
fn an_atomic_value_is_the_one_key_of_its_item() {
    assert_eq!(
        groups("group-by", "1 to 6", "(1 to 6) ! (. mod 3)").unwrap(),
        "1:1,4|2:2,5|0:3,6"
    );
    assert_eq!(
        groups(
            "group-adjacent",
            "('a', 'b', 'c', 'd')",
            "('x', 'x', 'y', 'x')"
        )
        .unwrap(),
        "x:a,b|y:c|x:d"
    );
    // Arrays and atomic values may stand side by side.
    assert_eq!(
        groups(
            "group-by",
            "('a', 'b', 'c', 'd')",
            "('x', ['y', 'x'], [], 'y')"
        )
        .unwrap(),
        "x:a,b|y:b,d"
    );
    assert_eq!(
        groups(
            "group-adjacent",
            "('a', 'b', 'c', 'd')",
            "('x', ['x'], ['x', 'y'], 1)"
        )
        .unwrap(),
        "x:a,b|x+y:c|1:d"
    );
    // An untyped key is a string for group-by, as in an array.
    assert_eq!(
        groups("group-by", "1 to 3", "(xs:untypedAtomic('1'), 1, '1')").unwrap(),
        "1:1,3|1:2"
    );
}

#[test]
fn keys_that_do_not_fit_the_items_are_an_error() {
    for function in ["group-by", "group-adjacent"] {
        // A key that is neither an array nor an atomic value.
        assert_eq!(
            groups(function, "1 to 2", "(1, map {})"),
            Err("XPTY0004".to_owned())
        );
        assert_eq!(
            groups(function, "1 to 2", "(1, <a/>)"),
            Err("XPTY0004".to_owned())
        );
        assert_eq!(
            groups(function, "1 to 2", "[1]"),
            Err("XPTY0004".to_owned())
        );
        assert_eq!(
            groups(function, "1 to 2", "([1], [abs#1])"),
            Err("FOTY0013".to_owned())
        );
    }
}
