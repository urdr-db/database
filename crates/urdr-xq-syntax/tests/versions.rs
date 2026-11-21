//! Grammar rules of the older language versions (XQuery 1.0 and 3.0, XPath
//! 2.0 and 3.0).

use urdr_xq_syntax::{Language, ParseOptions, Version, parse};

fn parses(language: Language, version: Version, src: &str) -> Result<(), &'static str> {
    let options = ParseOptions {
        language,
        version,
        ..ParseOptions::default()
    };
    parse(src, options).map(drop).map_err(|e| e.code())
}

fn xq(version: Version, src: &str) -> Result<(), &'static str> {
    parses(Language::XQuery, version, src)
}

fn xp(version: Version, src: &str) -> Result<(), &'static str> {
    parses(Language::XPath, version, src)
}

const V1: Version = Version::V1_0;
const V3: Version = Version::V3_0;
const V31: Version = Version::V3_1;

#[test]
fn newer_syntax_is_rejected() {
    for src in [
        "[1, 2]",
        "map { 1: 2 }",
        "array { 1 }",
        "-1 => abs()",
        "$m?key",
        "``[a]``",
        "text {}",
        "<a>{}</a>",
        "<a b='{}'/>",
        "ordered {}",
        "declare function local:f() { }; 1",
        "function() {}",
    ] {
        assert_eq!(xq(V3, src), Err("XPST0003"), "{src}");
        assert_eq!(xq(V1, src), Err("XPST0003"), "{src}");
        assert_eq!(xq(V31, src), Ok(()), "{src}");
    }
    for src in [
        "'a' || 'b'",
        "1 ! 2",
        "function($x) { $x }",
        "switch (1) case 1 return 2 default return 3",
        "try { 1 } catch * { 2 }",
        "for $x in 1 group by $x return $x",
        "for $x in 1 count $c return $c",
        "for tumbling window $w in 1 start when true() return $w",
        "for $x allowing empty in () return $x",
        "declare context item := 1; .",
        "declare decimal-format d; 1",
        "declare variable $v external := 1; $v",
        "declare %private function local:f() { 1 }; 1",
        "Q{urn:x}local",
        "1 instance of function(*)",
        "typeswitch (1) case xs:integer | xs:string return 1 default return 2",
        "namespace p { 'urn:x' }",
        "for $a in 1 where $a let $b := 2 return $b",
        "xquery encoding 'utf-8'; 1",
        "xquery version '3.0'; 1",
        "count#1",
    ] {
        assert_eq!(xq(V3, src), Ok(()), "{src}");
        assert!(xq(V1, src).is_err(), "{src}");
    }
    assert_eq!(xq(V1, "xquery version '3.0'; 1"), Err("XQST0031"));
    assert_eq!(xq(V3, "xquery version '3.1'; 1"), Err("XQST0031"));
    assert_eq!(xq(V31, "xquery version '1.0'; 1"), Ok(()));
    assert_eq!(
        xq(V3, "declare decimal-format d exponent-separator = 'x'; 1"),
        Err("XPST0003")
    );
    assert_eq!(xq(V3, "(#p content #) { 1 }"), Err("XPST0081"));
    assert_eq!(xq(V31, "(#p content #) { 1 }"), Ok(()));
}

#[test]
fn xpath_2_has_no_let_or_inline_functions() {
    assert_eq!(xp(V3, "let $x := 1 return $x"), Ok(()));
    assert_eq!(xp(V1, "let $x := 1 return $x"), Err("XPST0003"));
    assert_eq!(xp(V1, "for $x in 1 return $x"), Ok(()));
    assert_eq!(xp(V1, "function() { 1 }"), Err("XPST0003"));
}

#[test]
fn xquery_1_clause_order() {
    assert_eq!(
        xq(V1, "for $a in 1 let $b := 2 where $a order by $b return $a"),
        Ok(())
    );
    assert_eq!(
        xq(V1, "for $a in 1 where $a where $a return $a"),
        Err("XPST0003")
    );
    assert_eq!(
        xq(V1, "for $a in 1 order by $a where $a return $a"),
        Err("XPST0003")
    );
    assert_eq!(xq(V3, "for $a in 1 where $a where $a return $a"), Ok(()));
}

#[test]
fn reserved_function_names() {
    // Names reserved only from 3.0 or 3.1 on can be called in 1.0.
    let call = |name: &str| {
        format!(
            "declare default function namespace 'http://www.w3.org/2005/xquery-local-functions'; declare function local:{name}() {{ 1 }}; {name}()"
        )
    };
    for name in ["switch", "function", "namespace-node", "map", "array"] {
        assert_eq!(xq(V1, &call(name)), Ok(()), "{name}");
    }
    assert_eq!(xq(V3, &call("map")), Ok(()));
    assert_eq!(xq(V3, &call("switch")), Err("XPST0003"));
    assert_eq!(xq(V31, &call("map")), Err("XPST0003"));
    // XQuery 1.0 did not restrict the names of declared functions.
    assert_eq!(
        xq(
            V1,
            "declare default function namespace 'http://www.w3.org/2005/xquery-local-functions'; declare function attribute() { 1 }; local:attribute()"
        ),
        Ok(())
    );
    // namespace-node() is a kind test only from 3.0 on.
    assert_eq!(xq(V1, "/*/namespace-node()"), Ok(()));
}
