//! Updating expressions in the evaluator (U-02): pending update lists,
//! `copy … modify … return`, `transform with`, updating functions and
//! `invoke updating`.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_updating};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};
use urdr_xq_update::{PendingUpdates, Primitive};

/// Runs an updating query: its serialized result and its update list,
/// or the code of the static or dynamic error it raises.
fn run(q: &str) -> Result<(String, PendingUpdates), String> {
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.update = true;
    let module = analyze_query(q, &ctx, &NoModules).map_err(|e| format!("err:{}", e.code()))?;
    let plan = lower(&module).map_err(|e| format!("{e}"))?;
    let (seq, pul) =
        evaluate_updating(&plan, &DynamicContext::default()).map_err(|e| e.prefixed_code())?;
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    Ok((serialize(&seq, &params).unwrap(), pul))
}

/// The serialized result of a query that makes no top-level updates.
fn xml(q: &str) -> String {
    match run(q) {
        Ok((s, pul)) => {
            assert!(
                pul.is_empty(),
                "{q}: left {} updates",
                pul.primitives().len()
            );
            s
        }
        Err(e) => panic!("{q}: {e}"),
    }
}

/// The error code a query raises.
fn error(q: &str) -> String {
    match run(q) {
        Ok((s, _)) => panic!("{q} returned {s}"),
        Err(e) => e,
    }
}

#[test]
fn copy_modify_inserts() {
    assert_eq!(
        xml("copy $c := <a><b/></a> modify insert node <x/> into $c return $c"),
        "<a><b/><x/></a>"
    );
    assert_eq!(
        xml("copy $c := <a><b/></a> modify insert node <x/> as first into $c return $c"),
        "<a><x/><b/></a>"
    );
    assert_eq!(
        xml("copy $c := <a><b/></a> modify insert node <x/> before $c/b return $c"),
        "<a><x/><b/></a>"
    );
    assert_eq!(
        xml("copy $c := <a><b/></a> modify insert node <x/> after $c/b return $c"),
        "<a><b/><x/></a>"
    );
    // Atomic values become one text node; attributes go on the element.
    assert_eq!(
        xml(r#"copy $c := <a/> modify insert nodes (attribute y {"1"}, 1, 2) into $c return $c"#),
        r#"<a y="1">1 2</a>"#
    );
    // Attributes inserted next to a child go on its parent.
    assert_eq!(
        xml(r#"copy $c := <a><b/></a> modify insert node attribute y {"1"} after $c/b return $c"#),
        r#"<a y="1"><b/></a>"#
    );
}

#[test]
fn copy_modify_other_primitives() {
    assert_eq!(
        xml("copy $c := <a><b/><d/></a> modify delete node $c/b return $c"),
        "<a><d/></a>"
    );
    assert_eq!(
        xml("copy $c := <a><b/></a> modify replace node $c/b with <x/> return $c"),
        "<a><x/></a>"
    );
    assert_eq!(
        xml(r#"copy $c := <a y="1"/> modify replace value of node $c/@y with 2 return $c"#),
        r#"<a y="2"/>"#
    );
    assert_eq!(
        xml("copy $c := <a><b/>t</a> modify replace value of node $c with 'v' return $c"),
        "<a>v</a>"
    );
    assert_eq!(
        xml("copy $c := <a><b/></a> modify rename node $c/b as 'x' return $c"),
        "<a><x/></a>"
    );
    assert_eq!(
        xml(r#"copy $c := <a y="1"/> modify rename node $c/@y as "z" return $c"#),
        r#"<a z="1"/>"#
    );
    // Several copies, and a copy that is not changed.
    assert_eq!(
        xml("copy $a := <a/>, $b := <b/> modify insert node <x/> into $a return ($a, $b)"),
        "<a><x/></a><b/>"
    );
    // The source is not changed.
    assert_eq!(
        xml("let $s := <a/> return (copy $c := $s modify insert node <x/> into $c return $c, $s)"),
        "<a><x/></a><a/>"
    );
}

#[test]
fn copies_keep_namespaces() {
    assert_eq!(
        xml(r#"declare namespace p = "urn:p";
            copy $c := <p:a/> modify rename node $c as "p:b" return $c"#),
        r#"<p:b xmlns:p="urn:p"/>"#
    );
    assert_eq!(
        xml(r#"copy $c := (<r xmlns:q="urn:q"><e/></r>)/e modify () return $c"#),
        r#"<e xmlns:q="urn:q"/>"#
    );
}

#[test]
fn transform_with() {
    assert_eq!(
        xml("(<a/>, <b/>) transform with { insert node <x/> into . }"),
        "<a><x/></a><b><x/></b>"
    );
    assert_eq!(xml("<a><b/></a> transform with { delete node b }"), "<a/>");
}

#[test]
fn updating_functions() {
    assert_eq!(
        xml(
            "declare %updating function local:add($e) { insert node <x/> into $e };
             copy $c := <a/> modify local:add($c) return $c"
        ),
        "<a><x/></a>"
    );
    assert_eq!(
        xml("let $f := %updating function($e) { delete node $e/b }
             return copy $c := <a><b/></a> modify invoke updating $f($c) return $c"),
        "<a/>"
    );
    // Section 5.5 lets `invoke updating` call a simple function too.
    assert_eq!(
        xml("let $f := function($n) { $n + 1 } return invoke updating $f(1)"),
        "2"
    );
    // Calling an updating function item without `invoke updating`.
    assert_eq!(
        error("let $f := %updating function($e) { delete node $e/b } return $f(<a/>)"),
        "err:XUDY0038"
    );
}

#[test]
fn top_level_update_list() {
    let (result, pul) =
        run("let $a := <a><b/></a> return (delete node $a/b, rename node $a as 'z')").unwrap();
    assert_eq!(result, "");
    let kinds: Vec<&str> = pul
        .primitives()
        .iter()
        .map(|p| match p {
            Primitive::Delete { .. } => "delete",
            Primitive::Rename { .. } => "rename",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["delete", "rename"]);
    // A copy's updates never reach the query's list.
    let (_, pul) = run("copy $c := <a/> modify insert node <x/> into $c return $c").unwrap();
    assert!(pul.is_empty());
}

#[test]
fn dynamic_errors() {
    let e = |q: &str| error(q);
    assert_eq!(
        e("copy $c := <a/> modify insert node <x/> into $c/nothing return $c"),
        "err:XUDY0027"
    );
    assert_eq!(
        e("copy $c := <a/> modify insert node <x/> into ($c, $c) return $c"),
        "err:XUTY0005"
    );
    assert_eq!(
        e("copy $c := <a/> modify insert node <x/> before $c return $c"),
        "err:XUDY0029"
    );
    assert_eq!(
        e(r#"copy $c := <a/> modify insert nodes (<x/>, attribute y {"1"}) into $c return $c"#),
        "err:XUTY0004"
    );
    assert_eq!(
        e(r#"copy $c := document { <a/> } modify insert node attribute y {"1"} into $c return $c"#),
        "err:XUTY0022"
    );
    assert_eq!(
        e(
            r#"copy $c := document { <a/> } modify insert node attribute y {"1"} before $c/a return $c"#
        ),
        "err:XUDY0030"
    );
    assert_eq!(
        e("copy $c := <a/> modify delete node 1 return $c"),
        "err:XUTY0007"
    );
    assert_eq!(
        e("copy $c := <a/> modify replace node $c with <b/> return $c"),
        "err:XUDY0009"
    );
    assert_eq!(
        e(r#"copy $c := <a><b/></a> modify replace node $c/b with attribute y {"1"} return $c"#),
        "err:XUTY0010"
    );
    assert_eq!(
        e(r#"copy $c := <a y="1"/> modify replace node $c/@y with <b/> return $c"#),
        "err:XUTY0011"
    );
    assert_eq!(
        e("copy $c := <a>t</a> modify rename node $c/text() as 'x' return $c"),
        "err:XUTY0012"
    );
    assert_eq!(
        e("copy $c := (<a/>, <b/>) modify () return $c"),
        "err:XUTY0013"
    );
    assert_eq!(
        e("let $o := <o/> return copy $c := <a/> modify insert node <x/> into $o return $c"),
        "err:XUDY0014"
    );
    assert_eq!(
        e(
            "copy $c := <a><b/></a> modify (rename node $c/b as 'x', rename node $c/b as 'y') return $c"
        ),
        "err:XUDY0015"
    );
    assert_eq!(
        e(
            "copy $c := <a><!--c--></a> modify replace value of node $c/comment() with 'a--b' return $c"
        ),
        "err:XQDY0072"
    );
}

#[test]
fn put() {
    let (_, pul) = run("fn:put(<a/>, 'http://example.org/a.xml')").unwrap();
    let puts: Vec<(String, &str)> = pul
        .puts()
        .map(|(n, u)| (n.name().unwrap().local_name().to_owned(), u))
        .collect();
    assert_eq!(puts, [("a".to_owned(), "http://example.org/a.xml")]);
    assert_eq!(
        error("fn:put(text { 'x' }, 'http://example.org/a.xml')"),
        "err:FOUP0001"
    );
    assert_eq!(error("fn:put(<a/>, ':')"), "err:FOUP0002");
    assert_eq!(
        error("copy $c := <a/> modify fn:put($c, 'http://example.org/a.xml') return $c"),
        "err:XUDY0037"
    );
    // fn:put is updating, so it cannot be an operand.
    assert_eq!(
        error("count(fn:put(<a/>, 'http://example.org/a.xml'))"),
        "err:XUST0001"
    );
}

#[test]
fn document_functions() {
    let (_, pul) = run(
        "urdr:delete-document('db/c/a.xml'), urdr:rename-document('/db/c/b.xml', 'db/c/x.xml')",
    )
    .unwrap();
    let ops: Vec<String> = pul
        .primitives()
        .iter()
        .map(|p| match p {
            Primitive::DeleteDocument { uri } => format!("delete {uri}"),
            Primitive::RenameDocument { uri, to } => format!("rename {uri} {to}"),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(ops, ["delete db/c/a.xml", "rename /db/c/b.xml db/c/x.xml"]);
    assert_eq!(error("urdr:delete-document('a b')"), "err:FOUP0002");
    assert_eq!(
        error("copy $c := <a/> modify urdr:delete-document('db/c/a.xml') return $c"),
        "err:XUDY0037"
    );
    assert_eq!(
        error("count(urdr:rename-document('db/c/a.xml', 'db/c/b.xml'))"),
        "err:XUST0001"
    );
}

#[test]
fn a_copy_keeps_the_base_uri_of_its_original() {
    let q = |copied: &str| {
        format!(
            r#"declare base-uri "http://example.com/m/";
            let $a := <a xml:base="http://example.com/x/"><b xml:base="s/"/><c/></a>
            return copy $c := {copied} modify () return string(base-uri($c))"#
        )
    };
    assert_eq!(xml(&q("$a/c")), "http://example.com/x/");
    assert_eq!(xml(&q("document { $a }")), "http://example.com/m/");
    // Its own relative xml:base is resolved against the static base URI.
    assert_eq!(xml(&q("$a/b")), "http://example.com/m/s/");
}

#[test]
fn copies_follow_copy_namespaces() {
    assert_eq!(
        xml(r#"declare copy-namespaces no-preserve, inherit;
            copy $c := (<r xmlns:q="urn:q"><e/></r>)/e modify () return $c"#),
        "<e/>"
    );
}

/// The namespace URIs of the prefixes `a` and `b` on the element `path`
/// selects in the copy of `<v xmlns:a="a1" xmlns:b="b1"/>` after the
/// insert, under the given `copy-namespaces` mode.
fn inserted_prefixes(mode: &str, path: &str) -> String {
    xml(&format!(
        r#"declare copy-namespaces {mode};
        copy $d := <v xmlns:a="a1" xmlns:b="b1"/>
        modify insert node <w><x xmlns:a="a2"><y/></x></w> into $d
        return string-join(
          for $p in ("a", "b") return string(namespace-uri-for-prefix($p, $d{path})), ",")"#
    ))
}

#[test]
fn inserted_nodes_follow_copy_namespaces() {
    // inherit: the inserted nodes also get their new parent's bindings.
    assert_eq!(inserted_prefixes("preserve, inherit", "/w"), "a1,b1");
    assert_eq!(inserted_prefixes("preserve, inherit", "/w/x/y"), "a2,b1");
    // no-inherit: they keep only their own.
    assert_eq!(inserted_prefixes("preserve, no-inherit", "/w"), ",");
    assert_eq!(inserted_prefixes("preserve, no-inherit", "/w/x/y"), "a2,");
    // no-preserve: the content is copied keeping only the bindings its
    // names use, and the copy of $d loses its unused ones too.
    assert_eq!(inserted_prefixes("no-preserve, inherit", "/w/x/y"), ",");
}

#[test]
fn added_bindings_follow_copy_namespaces() {
    let q = |mode: &str, update: &str| {
        xml(&format!(
            r#"declare copy-namespaces preserve, {mode};
            declare namespace h = "urn:h";
            copy $e := <r><c/></r>
            modify {update}
            return string(namespace-uri-for-prefix("h", $e/c))"#
        ))
    };
    let rename = "rename node $e as xs:QName('h:r')";
    let attribute = "insert node attribute h:x {1} into $e";
    // A binding an update adds to an element reaches its descendants
    // only when inheriting.
    assert_eq!(q("inherit", rename), "urn:h");
    assert_eq!(q("no-inherit", rename), "");
    assert_eq!(q("inherit", attribute), "urn:h");
    assert_eq!(q("no-inherit", attribute), "");
}
