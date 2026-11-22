//! XQuery Update Facility 3.0 syntax (U-01), written as canonical printouts.

use urdr_xq_syntax::{Language, ParseOptions, parse, print_module};

fn options() -> ParseOptions {
    ParseOptions {
        update: true,
        ..ParseOptions::default()
    }
}

fn xu(src: &str) -> String {
    match parse(src, options()) {
        Ok(m) => print_module(&m, Language::XQuery),
        Err(e) => panic!("{src:?}: {e}"),
    }
}

fn err(src: &str) -> &'static str {
    match parse(src, options()) {
        Ok(m) => panic!("{src:?} parsed: {m:?}"),
        Err(e) => e.code(),
    }
}

/// Prints, parses the printout again and checks that it prints the same.
fn round_trip(src: &str) {
    let once = xu(src);
    assert_eq!(xu(&once), once, "{src:?}");
}

#[test]
fn insert() {
    assert_eq!(xu("insert node <a/> into $x"), "insert node <a/> into $x");
    assert_eq!(
        xu("insert nodes (<a/>, <b/>) as first into $x"),
        "insert nodes (<a/>, <b/>) as first into $x"
    );
    assert_eq!(
        xu("insert node <a/> as last into $x"),
        "insert node <a/> as last into $x"
    );
    assert_eq!(
        xu("insert node <a/> after $x/b"),
        "insert node <a/> after $x/child::b"
    );
    assert_eq!(
        xu("insert node <a/> before $x"),
        "insert node <a/> before $x"
    );
    assert_eq!(err("insert node <a/> as into $x"), "XPST0003");
    assert_eq!(err("insert node <a/> beside $x"), "XPST0003");
}

#[test]
fn delete_replace_rename() {
    assert_eq!(xu("delete node $x"), "delete node $x");
    assert_eq!(xu("delete nodes //b"), "delete nodes //child::b");
    assert_eq!(xu("replace node $x with <b/>"), "replace node $x with <b/>");
    assert_eq!(
        xu("replace value of node $x/@id with 'n1'"),
        "replace value of node $x/attribute::id with \"n1\""
    );
    assert_eq!(xu("rename node $x as 'y'"), "rename node $x as \"y\"");
    assert_eq!(
        xu("rename node $x as QName('u', 'p:y')"),
        "rename node $x as QName(\"u\", \"p:y\")"
    );
    assert_eq!(err("replace value node $x with 1"), "XPST0003");
    assert_eq!(err("rename node $x 'y'"), "XPST0003");
}

#[test]
fn copy_modify() {
    assert_eq!(
        xu("copy $c := $x, $d := $c/a modify delete node $d return $c"),
        "copy $c := $x, $d := $c/child::a modify delete node $d return $c"
    );
    assert_eq!(err("copy $c = $x modify () return $c"), "XPST0003");
    assert_eq!(err("copy $c := $x return $c"), "XPST0003");
}

#[test]
fn transform_with() {
    assert_eq!(
        xu("$x transform with { delete node a }"),
        "$x transform with {delete node child::a}"
    );
    assert_eq!(xu("$x transform with {}"), "$x transform with {}");
    // It binds tighter than `cast as` and looser than `=>`.
    assert_eq!(
        xu("$x => f() transform with {()} cast as xs:string"),
        "$x => f() transform with {()} cast as xs:string"
    );
    assert_eq!(
        xu("($x cast as xs:string) transform with {()}"),
        "($x cast as xs:string) transform with {()}"
    );
}

#[test]
fn invoke_updating() {
    assert_eq!(xu("invoke updating $f(1, 2)"), "invoke updating $f(1, 2)");
    assert_eq!(xu("invoke updating $f()"), "invoke updating $f()");
    assert_eq!(
        xu("invoke updating local:f#1($x)"),
        "invoke updating local:f#1($x)"
    );
}

#[test]
fn declarations() {
    assert_eq!(
        xu("declare updating function local:f($x) { delete node $x }; 1"),
        "declare %updating function local:f($x) {delete node $x};\n1"
    );
    assert_eq!(
        xu("declare %private updating function local:f() { () }; 1"),
        "declare %private %updating function local:f() {()};\n1"
    );
    assert_eq!(
        xu("declare revalidation skip; 1"),
        "declare revalidation skip;\n1"
    );
    assert_eq!(err("declare revalidation never; 1"), "XPST0003");
}

#[test]
fn keywords_stay_names() {
    // Without `node`, `$` or `updating` after them the keywords are element
    // names, as in XQuery 3.1.
    assert_eq!(xu("insert"), "child::insert");
    assert_eq!(xu("delete/node"), "child::delete/child::node");
    assert_eq!(xu("replace/value"), "child::replace/child::value");
    assert_eq!(
        xu("copy, rename, invoke"),
        "(child::copy, child::rename, child::invoke)"
    );
    assert_eq!(xu("$x/transform"), "$x/child::transform");
    assert_eq!(xu("replace('a', 'b', 'c')"), "replace(\"a\", \"b\", \"c\")");
}

#[test]
fn off_without_the_feature() {
    for q in [
        "insert node <a/> into $x",
        "delete node $x",
        "replace node $x with 1",
        "rename node $x as 'y'",
        "copy $c := 1 modify () return $c",
        "$x transform with {}",
        "invoke updating $f()",
        "declare revalidation skip; 1",
        "declare updating function local:f() { () }; 1",
    ] {
        assert!(parse(q, ParseOptions::default()).is_err(), "{q}");
    }
}

#[test]
fn printouts_parse_back() {
    for q in [
        "for $e in //entry return (delete node $e/note, insert node <n/> into $e)",
        "if ($x) then delete node $x else ()",
        "copy $c := <a><b/></a> modify (rename node $c/b as 'c', replace value of node $c with 'v') return $c",
        "let $f := %updating function($n) { delete node $n } return invoke updating $f(//a)",
        "<r>{ $x transform with { insert node <a/> into . } }</r>",
        "typeswitch ($x) case element() return delete node $x default return ()",
    ] {
        round_trip(q);
    }
}
