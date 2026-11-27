//! Parser unit tests, written as canonical printouts of parsed queries.

use urdr_xq_syntax::{Language, ParseOptions, parse, print_module};

fn xq(src: &str) -> String {
    match parse(src, ParseOptions::default()) {
        Ok(m) => print_module(&m, Language::XQuery),
        Err(e) => panic!("{src:?}: {e}"),
    }
}

fn xp(src: &str) -> String {
    let options = ParseOptions {
        language: Language::XPath,
        ..ParseOptions::default()
    };
    match parse(src, options) {
        Ok(m) => print_module(&m, Language::XPath),
        Err(e) => panic!("{src:?}: {e}"),
    }
}

fn err(src: &str) -> &'static str {
    match parse(src, ParseOptions::default()) {
        Ok(m) => panic!("{src:?} parsed: {m:?}"),
        Err(e) => e.code(),
    }
}

#[test]
fn precedence() {
    assert_eq!(xq("1 + 2 * 3"), "1 + 2 * 3");
    assert_eq!(xq("1 - 2 - 3"), "1 - 2 - 3");
    assert_eq!(xq("a or b and c"), "child::a or child::b and child::c");
    assert_eq!(xq("1 to 2 || 3"), "1 to 2 || 3");
    assert_eq!(xq("-1 => abs()"), "-1 => abs()");
    assert_eq!(xq("$a ! $b / c"), "$a ! $b/child::c");
    assert_eq!(xq("1 instance of xs:integer+"), "1 instance of xs:integer+");
    assert_eq!(
        xq("$x cast as xs:int? castable as xs:int"),
        "$x cast as xs:int? castable as xs:int"
    );
    assert_eq!(
        xq("a | b intersect c"),
        "child::a union child::b intersect child::c"
    );
}

#[test]
fn paths() {
    assert_eq!(xq("/"), "/");
    assert_eq!(xq("//a/@b/.."), "//child::a/attribute::b/parent::node()");
    assert_eq!(xq("a//text()[1]"), "child::a//child::text()[1]");
    assert_eq!(xq("(/) * 2"), "(/) * 2");
    assert_eq!(xq("$x/(a, b)[2]"), "$x/(child::a, child::b)[2]");
    assert_eq!(xq("attribute(id)"), "attribute::attribute(id)");
    assert_eq!(xq("Q{u}a/*:b/p:*"), "child::Q{u}a/child::*:b/child::p:*");
    assert_eq!(err("/ < a"), "XPST0003");
    assert_eq!(xq("/<a/>"), "/<a/>");
    assert_eq!(xp("/ < a"), "(/) < child::a");
}

#[test]
fn keywords_are_not_reserved() {
    assert_eq!(xq("for"), "child::for");
    assert_eq!(xq("if/then"), "child::if/child::then");
    assert_eq!(xq("element element {}"), "element element {}");
    assert_eq!(xq("text"), "child::text");
    assert_eq!(err("if(1)"), "XPST0003");
    assert_eq!(err("declare function switch() {1}; 1"), "XPST0003");
}

#[test]
fn flwor() {
    assert_eq!(
        xq(
            "for $x at $i in 1 to 3 let $y := $x where $y > 1 order by $y descending empty least count $c return $y"
        ),
        "for $x at $i in 1 to 3 let $y := $x where $y > 1 order by $y descending empty least count $c return $y"
    );
    assert_eq!(
        xq(
            "for tumbling window $w in 1 to 5 start $s when true() only end $e when $e - $s = 2 return $w"
        ),
        "for tumbling window $w in 1 to 5 start $s when true() only end $e when $e - $s = 2 return $w"
    );
    assert_eq!(xp("for $x in 1 return $x"), "for $x in 1 return $x");
    let xpath_where = parse(
        "for $x in 1 where $x return $x",
        ParseOptions {
            language: Language::XPath,
            ..ParseOptions::default()
        },
    );
    assert!(xpath_where.is_err());
}

#[test]
fn constructors() {
    assert_eq!(
        xq(r#"<a x="{1}&lt;""" y='z'>t{{&#x41;<b/>{()}</a>"#),
        r#"<a x="{1}&#x3C;""" y="z">t{{&#x41;<b/>{()}</a>"#
    );
    assert_eq!(xq("<a>{}</a>"), "<a>{}</a>");
    assert_eq!(err("<a></b>"), "XQST0118");
    // A processing-instruction test's string is space-normalized and must
    // then be an NCName.
    assert_eq!(
        xq("processing-instruction(' b ')"),
        "child::processing-instruction(\"b\")"
    );
    assert_eq!(err("processing-instruction('p:b')"), "XPTY0004");
    assert_eq!(
        xq("declare base-uri ' http://x.org/a\n b '; 1"),
        "declare base-uri \"http://x.org/a b\";\n1"
    );
    assert_eq!(err("<a x='1'y='2'/>"), "XPST0003");
    assert_eq!(xq("element {'a'} {1}"), "element {\"a\"} {1}");
    assert_eq!(xq("namespace p {'u'}"), "namespace p {\"u\"}");
    assert_eq!(xq("map{1:2, 'a': ()}"), "map {1 : 2, \"a\" : ()}");
    assert_eq!(xq("[1, (2, 3)]?2"), "[1, (2, 3)]?2");
    assert_eq!(xq("``[a`{1}`b]``"), "``[a`{1}`b]``");
    assert_eq!(xq("(# p:x y #) {1}"), "(# p:x y #) {1}");
}

#[test]
fn functions() {
    assert_eq!(xq("f(?, 1)"), "f(?, 1)");
    assert_eq!(xq("concat#3"), "concat#3");
    assert_eq!(
        xq("%private function($a as xs:int) as xs:int* {$a}"),
        "%private function($a as xs:int) as xs:int* {$a}"
    );
    assert_eq!(xq("$f($x)(1)"), "$f($x)(1)");
    assert_eq!(
        xq("1 instance of (function() as item())?"),
        "1 instance of (function() as item())?"
    );
}

#[test]
fn prolog() {
    assert_eq!(
        xq(
            r#"xquery version "3.1"; declare namespace p = "u"; declare variable $v external := 1; declare function p:f($a) {$a}; p:f($v)"#
        ),
        "xquery version \"3.1\";\ndeclare namespace p = \"u\";\ndeclare variable $v external := 1;\ndeclare function p:f($a) {$a};\np:f($v)"
    );
    assert_eq!(err(r#"xquery version "2.0"; 1"#), "XQST0031");
    assert_eq!(err(r#"xquery encoding "1x"; 1"#), "XQST0087");
    assert_eq!(
        err(r#"declare variable $v := 1; declare namespace p = "u"; 1"#),
        "XPST0003"
    );
    let lib = xq(r#"module namespace m = "u"; declare function m:f() {1};"#);
    assert_eq!(
        lib,
        "module namespace m = \"u\";\ndeclare function m:f() {1};\n"
    );
}

#[test]
fn literals_and_references() {
    assert_eq!(xq("'a''b' || \"&amp;\""), "\"a'b\" || \"&amp;\"");
    assert_eq!(xp("'&amp;'"), "\"&amp;\"");
    assert_eq!(err("'&#0;'"), "XQST0090");
    assert_eq!(err("'&#;'"), "XPST0003");
    assert_eq!(err("'&bogus;'"), "XPST0003");
}

#[test]
fn deep_nesting_is_an_error_not_a_crash() {
    let src = format!("{}1{}", "(".repeat(5000), ")".repeat(5000));
    let worker = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(move || parse(&src, ParseOptions::default()).map_err(|e| e.code()));
    let result = worker.map(|h| h.join());
    assert!(matches!(result, Ok(Ok(Err("XPST0003")))));
}

/// Where a query fails to parse: the bytes of the error's span.
fn err_at(src: &str) -> (u32, u32) {
    match parse(src, ParseOptions::default()) {
        Ok(m) => panic!("{src:?} parsed: {m:?}"),
        Err(e) => (e.span().start, e.span().end),
    }
}

/// The parser keeps the tokens it read last, since it looks at each many
/// times. One place gives another token in operand mode than in operator
/// mode, and the parser reads some places in both.
#[test]
fn one_place_read_as_operand_and_as_operator() {
    assert_eq!(xq("1 < 2"), "1 < 2");
    assert_eq!(xq("(1, <a/>)"), "(1, <a/>)");
    assert_eq!(xq("1 < a / b"), "1 < child::a/child::b");
    assert_eq!(xq("<a>{1 < 2}</a> < <b/>"), "<a>{1 < 2}</a> < <b/>");
    assert_eq!(xq("5 * /"), "5 * (/)");
    assert_eq!(xq("(/) * 5"), "(/) * 5");
    assert_eq!(
        xq("if (1) then <a b='{2 < 3}'/> else 4 <5"),
        "if (1) then <a b=\"{2 < 3}\"/> else 4 < 5"
    );
    assert_eq!(
        xq("``[a `{1 < 2}` b]`` < ``[]``"),
        "``[a `{1 < 2}` b]`` < ``[]``"
    );
    assert_eq!(xq("(# a:b c #) { 1 < 2 }"), "(# a:b c #) {1 < 2}");
    assert_eq!(xq("1 (: < :) < (: <a/> :) 2"), "1 < 2");
    assert_eq!(
        xq("a < b, <b/> < c, c <d"),
        "(child::a < child::b, <b/> < child::c, child::c < child::d)"
    );
    assert_eq!(xq("1 <<2, 1 >> <a/>"), "(1 << 2, 1 >> <a/>)");
}

/// An error names the same place whether the parser had read its token
/// before, looking ahead, or not.
#[test]
fn where_a_query_fails_to_parse() {
    assert_eq!(err_at("1 +"), (3, 3));
    assert_eq!(err_at("1 + + * 2"), (8, 9));
    assert_eq!(err_at("for $x in (1, 2) retrun $x"), (17, 23));
    assert_eq!(err_at("<a>{1 +}</a>"), (7, 8));
    assert_eq!(err_at("1 instance off xs:integer"), (2, 10));
    assert_eq!(err_at("(: c :) 1 (: d :) + (: e :) )"), (28, 29));
    assert_eq!(err_at("1 < <a>"), (7, 7));
    assert_eq!(err_at("let $x := 1 return $x treat xs:integer"), (22, 27));
    assert_eq!(err_at("1 castable as"), (13, 13));
    assert_eq!(err_at("a/b[1 to]"), (8, 9));
    assert_eq!(err_at("/ < a"), (2, 3));
    assert_eq!(err_at("1 <a/>/b"), (5, 6));
}
