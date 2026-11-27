//! The content of an element or document constructor is built straight
//! into the node where a sequence, a conditional, a FLWOR expression, a
//! simple map or a pragma stands between the constructor and the
//! constructors of its content, instead of building each of those nodes
//! as a tree of its own and copying it in (performance review of
//! 25 Nov 2026, finding Q4). The nodes, their namespaces and the errors
//! must be those of the copy, so each case here is asked both ways: with
//! the content where the walk reaches it, and bound to a variable first,
//! which builds it apart and copies it.

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, Interrupt, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

/// `local:d` writes a node out with everything a copy could get wrong:
/// each element's name, whether it is untyped, its in-scope namespaces and
/// its attributes in order, then its children.
pub(crate) const PROLOG: &str = "
declare namespace urdr = 'urn:urdr';
declare variable $one := (1, 2)[. lt 2];
declare function local:d($n as node()) as xs:string {
  typeswitch ($n)
  case document-node() return concat('doc(', string-join($n/node() ! local:d(.), ''), ')')
  case element() return concat(
    '<', name($n), '{', namespace-uri($n), '}',
    if ($n instance of element(*, xs:untyped)) then '!untyped' else '',
    string-join(
      for $p in in-scope-prefixes($n)[. ne 'xml'] order by $p
      return concat(' ', $p, '=', namespace-uri-for-prefix($p, $n)), ''),
    string-join($n/@* ! concat(' @', name(.), '{', namespace-uri(.), '}=', .), ''),
    '>', string-join($n/node() ! local:d(.), ''), '</>')
  case text() return concat('[', $n, ']')
  case comment() return concat('<!--', $n, '-->')
  case processing-instruction() return concat('<?', name($n), ' ', $n, '?>')
  default return '?'
};
";

/// What the walk goes through on its way to the content `C`.
const WALKED: &[&str] = &[
    "if ($one = 1) then (C) else ()",
    "for $i in $one return (C)",
    "$one ! (C)",
    "let $x := $one return ((), (C), ())",
    "for $i in (0, $one) return if ($i = 1) then ($i ! (C)) else ()",
    "(# urdr:xpath1-compatibility no #) { if ($one = 1) then (C) else () }",
    "(# urdr:static-base-uri http://example.com/b/ #) { for $i in $one return (C) }",
    "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/codepoint #) \
     { $one ! (C) }",
];

pub(crate) fn run_with(q: &str, dc: &DynamicContext) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).map_err(|e| e.code().to_string())?;
    let plan = lower(&module).map_err(|e| format!("{e:?}"))?;
    let seq = evaluate_to_sequence(&plan, dc).map_err(|e| e.code.to_string())?;
    Ok(serialize(&seq, &Params::for_method(Method::Text)).unwrap())
}

pub(crate) fn run(q: &str) -> Result<String, String> {
    run_with(q, &DynamicContext::default())
}

/// The query that builds `content` in place: `frame` with its `X`
/// replaced by the content inside `walked`. `LET` binds a variable
/// nothing reads, so the parent is reached the same way in both queries.
fn in_place(prolog: &str, frame: &str, walked: &str, content: &str) -> String {
    let content = walked.replace('C', content);
    let built = frame
        .replace("LET", "let $v := 0 return")
        .replace('X', &content);
    format!("{prolog}{PROLOG}local:d({built})")
}

/// The query that builds `content` apart: the same expression bound to
/// a variable where `frame` says `LET`, and the variable where it says
/// `X`.
fn apart(prolog: &str, frame: &str, walked: &str, content: &str) -> String {
    let content = walked.replace('C', content);
    let built = frame
        .replace('X', "$v")
        .replace("LET", &format!("let $v := ({content}) return"));
    format!("{prolog}{PROLOG}local:d({built})")
}

/// `content` in `frame` under the declarations `prolog`, asked both
/// ways through each of [`WALKED`]: the answers agree, and the one answer
/// is returned.
fn both_under(prolog: &str, frame: &str, content: &str) -> Result<String, String> {
    both_through(WALKED, prolog, frame, content)
}

/// [`both_under`], through each of `walked` only.
fn both_through(
    walked: &[&str],
    prolog: &str,
    frame: &str,
    content: &str,
) -> Result<String, String> {
    let mut answer = None;
    for walked in walked {
        let a = in_place(prolog, frame, walked, content);
        let b = apart(prolog, frame, walked, content);
        let (ra, rb) = (run(&a), run(&b));
        assert_eq!(ra, rb, "in place: {a}\napart: {b}");
        match &answer {
            None => answer = Some(ra),
            Some(first) => assert_eq!(first, &ra, "{a}"),
        }
    }
    answer.unwrap()
}

fn both(frame: &str, content: &str) -> Result<String, String> {
    both_under("", frame, content)
}

fn ok(frame: &str, content: &str) -> String {
    both(frame, content).unwrap_or_else(|e| panic!("{frame} with {content}: {e}"))
}

fn err(frame: &str, content: &str) -> String {
    match both(frame, content) {
        Ok(v) => panic!("{frame} with {content}: no error, but {v}"),
        Err(e) => e,
    }
}

/// Parents with no namespaces, with a default namespace and prefixes
/// that namespace fixup chose, inside direct constructors that declare
/// namespaces, and a document node. The content stands for `X`, or is
/// bound to a variable at `LET`: in the same static context, so not
/// outside a direct constructor that declares namespaces.
pub(crate) const FRAMES: &[&str] = &[
    "LET <a>{ X }</a>",
    "LET element {QName('urn:d', 'a')} { namespace q {'urn:q'}, attribute {QName('urn:r', 'r:x')} {1}, X }",
    "LET element {QName('urn:p', 'p:a')} { X }",
    "<o xmlns:z='urn:z' xmlns='urn:od'>{ LET <z:a q='1'>{ X }</z:a> }</o>",
    "<a xmlns='urn:d' xmlns:p='urn:pa'>{ LET <b>{ X }</b> }</a>",
    "LET element {QName('urn:n', 'ns0:a')} { attribute {QName('urn:m', 'ns1:x')} {1}, X }",
    "LET document { X }",
    "document { <top xmlns:t='urn:t'>{ LET <mid>{ X }</mid> }</top> }",
];

/// Content whose namespaces need fixup, clash with the parent's, or come
/// from copied nodes.
pub(crate) const NAMESPACED: &[&str] = &[
    "<e/>",
    "<e><f/></e>",
    "<e xmlns='urn:e'><f/><g xmlns=''/></e>",
    "<e xmlns=''><f/></e>",
    "<p:e xmlns:p='urn:other'><p:f/></p:e>",
    "<q:e xmlns:q='urn:q'/>",
    "element e { element {QName('urn:d', 'g')} { element h {} } }",
    "element {QName('urn:r2', 'r:e')} { attribute {QName('urn:r3', 'r:y')} {2}, <f/>, element g {} }",
    "element {QName('urn:r', 'r:e')} { attribute {QName('urn:r', 'x')} {2}, <f r='1'/> }",
    "element e { attribute {QName('urn:n', 'x')} {1}, element f { attribute {QName('urn:m', 'x')} {1} } }",
    "element e { attribute {QName('urn:m', 'ns0:x')} {1}, attribute {QName('urn:n', 'ns0:y')} {1} }",
    "<e>{ namespace q {'urn:q2'}, namespace w {'urn:w'} }<f/></e>",
    "<e>{ attribute {QName('urn:r3', 'r:y')} {2} }<f/><g>{ $one ! <h/> }</g></e>",
    "<e xmlns:w='urn:w'><f>{ $one ! attribute {QName('urn:r', 'x')} {1}, $one ! <g/> }</f></e>",
    "element {QName('urn:k', 'k:e')} { namespace {''} {'urn:dd'}, element f {}, <g/> }",
    "<e>{ for $i in 1 to 2 return <f>{ if ($i = 1) then <g xmlns:q='urn:q3'/> \
     else (attribute {QName('urn:r', 'x')} {$i}, <h/>) }</f> }</e>",
    "<e>{ $one ! element {QName('urn:u', 'u:f')} { $one ! element g { $one ! <h/> } } }</e>",
    "let $s := <s:src xmlns:s='urn:s' xmlns:q='urn:qq' a='1'><s:k/><k2 xmlns:s='urn:s2' s:b='2'/><n xmlns=''/></s:src> \
     return <e>{ $s/@a, $s, $s/*, <f>{ $s/k2 }</f> }</e>",
    "let $s := <src xmlns='urn:d' xmlns:p='urn:p'><k p:a='1'/></src> return ($s/*, <e>{ $s/* }</e>)",
    "(<e/>, <f xmlns='urn:f'/>, <e><f/></e>)",
    "document { <e xmlns:w='urn:w'/>, 'text' }",
];

#[test]
fn elements_have_the_namespaces_of_their_copies() {
    for frame in FRAMES {
        for content in NAMESPACED {
            let _ = both(frame, content);
        }
    }
    // The copy inherits what its new parent has, declares what it needs,
    // and an element in no namespace undeclares the default.
    assert_eq!(
        ok(FRAMES[1], "<e><f/></e>"),
        "<a{urn:d} =urn:d q=urn:q r=urn:r @r:x{urn:r}=1><e{} q=urn:q r=urn:r><f{} q=urn:q r=urn:r></></></>"
    );
    // A prefix the parent binds otherwise is declared again.
    assert_eq!(
        ok(FRAMES[2], "<p:e xmlns:p='urn:other'><p:f/></p:e>"),
        "<p:a{urn:p} p=urn:p><p:e{urn:other} p=urn:other><p:f{urn:other} p=urn:other></></></>"
    );
    // An element copied into one whose prefixes namespace fixup chose
    // inherits them.
    assert_eq!(
        ok(
            FRAMES[1],
            "element {QName('urn:r2', 'r:e')} { attribute {QName('urn:r3', 'r:y')} {2}, <f/>, element g {} }"
        ),
        "<a{urn:d} =urn:d q=urn:q r=urn:r @r:x{urn:r}=1>\
         <r:e{urn:r2} =urn:d ns0=urn:r3 q=urn:q r=urn:r2 @ns0:y{urn:r3}=2>\
         <f{} ns0=urn:r3 q=urn:q r=urn:r2></><g{} ns0=urn:r3 q=urn:q r=urn:r2></></></>"
    );
    // A child written inside a direct constructor does not have the
    // prefix fixup chose for its parent: in the copy it has what the new
    // parent binds the prefix to, and so has what is built into it.
    assert_eq!(
        ok(
            FRAMES[1],
            "<e>{ attribute {QName('urn:r3', 'r:y')} {2} }<f/><g>{ $one ! <h/> }</g></e>"
        ),
        "<a{urn:d} =urn:d q=urn:q r=urn:r @r:x{urn:r}=1>\
         <e{} q=urn:q r=urn:r3 @r:y{urn:r3}=2>\
         <f{} q=urn:q r=urn:r></><g{} q=urn:q r=urn:r><h{} q=urn:q r=urn:r></></></></>"
    );
}

#[test]
fn attributes_and_namespace_nodes_join_the_open_element() {
    let contents = [
        "attribute x {1}",
        "attribute {QName('urn:n', 'x')} {1}",
        "attribute {QName('urn:n', 'n:x')} {1}",
        "attribute {QName('urn:m', 'ns0:x')} {1}, attribute {QName('urn:n', 'y')} {2}",
        "attribute {QName('urn:other', 'p:x')} {1}",
        "attribute {QName('urn:other', 'q:x')} {1}, attribute {QName('urn:r', 'x')} {2}",
        "attribute xml:id {'  a  b '}, attribute xml:space {'preserve'}",
        "namespace w {'urn:w'}",
        "namespace w {'urn:w'}, attribute {QName('urn:w', 'w:x')} {1}, attribute {QName('urn:w2', 'w:y')} {1}",
        "namespace q {'urn:q'}",
        "namespace q {'urn:elsewhere'}",
        "namespace {''} {'urn:dflt'}",
        "namespace p {'urn:clash'}",
        "namespace z {'urn:clash'}",
        "namespace ns0 {'urn:clash'}",
        "namespace xml {'http://www.w3.org/XML/1998/namespace'}",
        "attribute x {1}, attribute x {2}",
        "<e/>, attribute x {1}",
        "'t', namespace w {'urn:w'}",
        "comment {'c'}, attribute x {1}",
    ];
    for frame in FRAMES {
        for content in contents {
            let _ = both(frame, content);
        }
    }
    // An attribute in a namespace with no prefix gets the prefix it has
    // on its own.
    assert_eq!(
        ok(FRAMES[0], "attribute {QName('urn:n', 'x')} {1}"),
        "<a{} ns0=urn:n @ns0:x{urn:n}=1></>"
    );
    // It keeps that prefix where the parent can declare it again. (The
    // content makes no element and uses no prefix, so it may be bound
    // outside the direct constructors.)
    assert_eq!(
        ok(
            "LET <o xmlns:ns0='urn:o'><a>{ X }</a></o>",
            "attribute {QName('urn:n', 'x')} {1}"
        ),
        "<o{} ns0=urn:o><a{} ns0=urn:n @ns0:x{urn:n}=1></></>"
    );
    assert_eq!(
        err(FRAMES[0], "attribute x {1}, attribute x {2}"),
        "XQDY0025"
    );
    assert_eq!(err(FRAMES[0], "<e/>, attribute x {1}"), "XQTY0024");
    assert_eq!(err(FRAMES[0], "'t', namespace w {'urn:w'}"), "XQTY0024");
    // A prefix fixup chose for the element's name gives way to a
    // namespace node; a prefix the element was written with does not.
    assert_eq!(
        ok(FRAMES[2], "namespace p {'urn:clash'}"),
        "<ns0:a{urn:p} ns0=urn:p p=urn:clash></>"
    );
    assert_eq!(err(FRAMES[3], "namespace z {'urn:clash'}"), "XQDY0102");
    assert_eq!(err(FRAMES[6], "attribute x {1}"), "XPTY0004");
}

#[test]
fn atomic_values_are_joined_as_before() {
    let frame = FRAMES[0];
    for (content, expected) in [
        ("1, 2", "<a{}>[1 2]</>"),
        ("for $i in 1 to 3 return $i", "<a{}>[1 2 3]</>"),
        (
            "for $i in 1 to 3 return if ($i = 2) then () else $i",
            "<a{}>[1 3]</>",
        ),
        (
            "(1 to 3) ! (if (. = 2) then text {'-'} else .)",
            "<a{}>[1-3]</>",
        ),
        ("1, text { () }, 2", "<a{}>[1 2]</>"),
        ("1, text { '' }, 2", "<a{}>[12]</>"),
        (
            "1, (if ($one = 1) then text { '' } else ()), 2",
            "<a{}>[12]</>",
        ),
        ("1, (for $i in 1 to 2 return ()), 2", "<a{}>[1 2]</>"),
        ("1, <e/>, 2, 3", "<a{}>[1]<e{}></>[2 3]</>"),
        ("1, comment {'c'}, 2", "<a{}>[1]<!--c-->[2]</>"),
        (
            "1, processing-instruction p {'d'}, 2",
            "<a{}>[1]<?p d?>[2]</>",
        ),
        ("[1, [2, 3]], 4, [], 5", "<a{}>[1 2 3 4 5]</>"),
        ("'', '', 'x'", "<a{}>[  x]</>"),
        (
            "for $i in 1 to 2 return ('a', text {'b'}, 'c')",
            "<a{}>[abc abc]</>",
        ),
        ("(), ()", "<a{}></>"),
    ] {
        assert_eq!(ok(frame, content), expected, "{content}");
    }
    // The values of two enclosed expressions are not joined by a space.
    assert_eq!(
        run(&format!(
            "{PROLOG}local:d(<a>{{ for $i in 1 to 2 return $i }}{{ $one ! 3 }}</a>)"
        )),
        Ok("<a{}>[1 23]</>".to_owned())
    );
}

#[test]
fn errors_are_those_of_the_copy() {
    for frame in FRAMES {
        for (content, code) in [
            ("map {}", "XQTY0105"),
            ("<e/>, abs#1", "XQTY0105"),
            // An error in a later operand, after nodes were built.
            ("<e/>, 't', error()", "FOER0000"),
            (
                "for $i in 1 to 3 return if ($i = 3) then error() else <e/>",
                "FOER0000",
            ),
            ("<e>{ <f/>, error() }</e>", "FOER0000"),
            (
                "<e>{ attribute y {1}, attribute y { error() } }</e>",
                "FOER0000",
            ),
            ("comment { 'a--b' }", "XQDY0072"),
            ("processing-instruction xml { 'a' }", "XQDY0064"),
            ("processing-instruction p { 'a?>b' }", "XQDY0026"),
            ("attribute xmlns { 'a' }", "XQDY0044"),
            ("namespace xmlns { 'urn:a' }", "XQDY0101"),
            ("element { 'zz:undeclared' } {}", "XQDY0074"),
            ("<e>{ attribute x {1}, attribute x {2} }</e>", "XQDY0025"),
            ("<e>{ 1, attribute x {1} }</e>", "XQTY0024"),
            (
                "element {QName('urn:k', 'k:e')} { namespace k {'urn:other'}, namespace k {'urn:third'} }",
                "XQDY0102",
            ),
        ] {
            assert_eq!(err(frame, content), code, "{frame} with {content}");
        }
    }
}

#[test]
fn the_first_error_is_the_one_raised() {
    // Items are added as they come: what cannot be added is found before
    // a later item is computed. (A variable would hold the whole value
    // first, so this is not asked both ways.)
    for walked in WALKED {
        for (content, code) in [
            ("<e/>, attribute x {1}, error()", "XQTY0024"),
            ("attribute x {1}, attribute x {2}, error()", "XQDY0025"),
            ("map {}, error()", "XQTY0105"),
            ("attribute x {1}, attribute x { error() }", "FOER0000"),
            ("attribute x { error() }, map {}", "FOER0000"),
            ("<e>{ error() }</e>, map {}", "FOER0000"),
        ] {
            let q = in_place("", FRAMES[0], walked, content);
            assert_eq!(run(&q), Err(code.to_owned()), "{q}");
        }
        let q = in_place("", FRAMES[6], walked, "<e/>, attribute x {1}, error()");
        assert_eq!(run(&q), Err("XPTY0004".to_owned()), "{q}");
    }
}

#[test]
fn a_failed_constructor_leaves_nothing_behind() {
    // Nodes were built into the parent before the error: the parent is
    // abandoned whole.
    for content in [
        "for $i in 1 to 3 return if ($i = 3) then error() else <b>{$i}</b>",
        "(1 to 3) ! (if (. = 3) then attribute x {.} else <b/>)",
        "if ($one = 1) then (<b/>, <c>{ <d/>, error() }</c>) else ()",
    ] {
        let q = format!(
            "{PROLOG}let $r := <r>{{ try {{ <a>{{ {content} }}</a> }} catch * {{ 'caught' }} }}</r> \
             return local:d($r)"
        );
        assert_eq!(run(&q), Ok("<r{}>[caught]</>".to_owned()), "{q}");
    }
    // An error caught inside the content: what the `try` gave before it
    // is not there either, and the rest of the content is.
    for content in [
        "for $i in 1 to 3 return if ($i = 3) then error() else <b>{$i}</b>",
        "if ($one = 1) then (<b/>, <c>{ <d/>, error() }</c>) else ()",
    ] {
        let q = format!(
            "{PROLOG}local:d(<r>{{ for $i in $one return try {{ {content} }} catch * {{ 'caught' }}, \
             <z/> }}</r>)"
        );
        assert_eq!(run(&q), Ok("<r{}>[caught]<z{}></></>".to_owned()), "{q}");
    }
}

#[test]
fn a_document_in_the_content_gives_its_children() {
    // The content of a document constructor the walk finds is built as
    // children of the open node. Every kind of content, in every parent.
    for frame in FRAMES {
        for content in NAMESPACED {
            let _ = both(frame, &format!("document {{ {content} }}"));
            let _ = both(
                frame,
                &format!("<w xmlns:w='urn:w2'/>, document {{ 't', document {{ {content} }} }}, 1"),
            );
        }
    }
    for (content, expected) in [
        ("document { <e/>, 'x' }", "<a{}><e{}></>[x]</>"),
        ("document { () }", "<a{}></>"),
        // Atomic values are joined inside the document and not across
        // its ends; its text merges with the text beside it.
        ("1, document { 2, 3 }, 4", "<a{}>[12 34]</>"),
        ("document { 1 }, document { 2 }", "<a{}>[12]</>"),
        (
            "text {'a'}, document { text {'b'}, <e/>, 'c', 'd' }, text {'e'}",
            "<a{}>[ab]<e{}></>[c de]</>",
        ),
        (
            "document { for $i in 1 to 2 return (<e>{$i}</e>, $i, $i) }",
            "<a{}><e{}>[1]</>[1 1]<e{}>[2]</>[2 2]</>",
        ),
        (
            "document { document { comment {'c'} }, processing-instruction p {'d'} }",
            "<a{}><!--c--><?p d?></>",
        ),
        // Nodes copied into the document, and its elements, have no
        // namespaces but their own until they stand in the parent.
        (
            "let $s := <s xmlns:q='urn:qq'><k/></s> return document { $s/k, <e xmlns:w='urn:w'><f/></e> }",
            "<a{}><k{} q=urn:qq></><e{} w=urn:w><f{} w=urn:w></></></>",
        ),
        // An attribute may follow a document that gave nothing, and not
        // one that gave a child.
        ("document { () }, attribute x {1}", "<a{} @x{}=1></>"),
        (
            "attribute x {1}, document { <e/> }",
            "<a{} @x{}=1><e{}></></>",
        ),
        ("document { <e/> }, attribute x {1}", "XQTY0024"),
        ("document { '' }, attribute x {1}", "<a{} @x{}=1></>"),
        // A document node takes no attribute and no namespace node,
        // whatever its children then go into.
        ("document { attribute x {1} }", "XPTY0004"),
        ("document { <e/>, namespace p {'urn:p'} }", "XPTY0004"),
        ("document { $one ! attribute x {1} }", "XPTY0004"),
        ("attribute x {1}, document { <e x='1'/>/@x }", "XPTY0004"),
        ("document { map {} }", "XQTY0105"),
        ("document { <e>{ <f/>, error() }</e> }", "FOER0000"),
        ("document { <e>{ 1, attribute x {1} }</e> }", "XQTY0024"),
        // The element after it is in the content of the parent again.
        (
            "document { <e/> }, <f>{ attribute x {1} }</f>",
            "<a{}><e{}></><f{} @x{}=1></></>",
        ),
    ] {
        let answer = both(FRAMES[0], content);
        let answer = answer.as_deref().unwrap_or_else(|e| e);
        assert_eq!(answer, expected, "{content}");
    }
    // Under XSLT's attribute rules a document is an item like any other:
    // it ends the leading attributes, the rules do not hold inside it,
    // and they hold again after it.
    for (content, expected) in [
        (
            "attribute x {1}, attribute x {2}, document { <e/> }",
            "<a{} @x{}=2><e{}></></>",
        ),
        (
            "attribute x {1}, document { <e/> }, attribute y {2}",
            "XTDE0410",
        ),
        ("document { () }, attribute x {1}", "XTDE0410"),
        ("attribute x {1}, document { attribute y {2} }", "XPTY0004"),
        ("document { <e/>, attribute y {2} }", "XPTY0004"),
        (
            "attribute x {1}, document { urdr:attributes-first((<e/>, 'x')) }, <f/>",
            "<a{} @x{}=1><e{}></>[x]<f{}></></>",
        ),
        (
            "document { urdr:attributes-first((attribute x {1}, attribute x {2})) }",
            "XPTY0004",
        ),
        (
            "document { <e>{ urdr:attributes-first((attribute x {1}, attribute x {2}, <f/>)) }</e> }, \
             namespace p {'urn:p'}",
            "XQTY0024",
        ),
    ] {
        let call = format!("urdr:attributes-first(({content}))");
        let answer = both(FRAMES[0], &call);
        let answer = answer.as_deref().unwrap_or_else(|e| e);
        assert_eq!(answer, expected, "{call}");
    }
    // A document constructor whose own copy-namespaces mode is another is
    // built apart, as before.
    for pragma in [
        "(# urdr:copy-namespaces no-preserve, inherit #)",
        "(# urdr:copy-namespaces preserve, no-inherit #)",
    ] {
        let source = "let $s := <s:src xmlns:s='urn:s' xmlns:q='urn:qq'><s:k/></s:src> return ";
        for frame in [FRAMES[1], FRAMES[3], FRAMES[6]] {
            let content = format!("{source}{pragma} {{ document {{ $s, <e>{{ $s/* }}</e> }} }}");
            both(frame, &content).unwrap_or_else(|e| panic!("{frame} with {content}: {e}"));
        }
    }
}

#[test]
fn construction_and_copy_namespaces_modes_decide_as_before() {
    let source = "let $s := <s:src xmlns:s='urn:s' xmlns:q='urn:qq' a='1'><s:k/></s:src> return ";
    // Fewer ways in and fewer parents, for there are many modes.
    let walked = [WALKED[0], WALKED[4]];
    let frames = [FRAMES[1], FRAMES[3], FRAMES[4], FRAMES[6]];
    for construction in ["strip", "preserve"] {
        for preserve in ["preserve", "no-preserve"] {
            for inherit in ["inherit", "no-inherit"] {
                let prolog = format!(
                    "declare construction {construction}; \
                     declare copy-namespaces {preserve}, {inherit};"
                );
                for frame in frames {
                    for content in NAMESPACED {
                        let _ = both_through(&walked, &prolog, frame, content);
                    }
                    for content in [
                        format!("{source}<e>{{ $s, <f><g/></f> }}</e>"),
                        format!("{source}($s, <e xmlns:w='urn:w'><f/></e>)"),
                    ] {
                        both_through(&walked, &prolog, frame, &content)
                            .unwrap_or_else(|e| panic!("{prolog} {frame} with {content}: {e}"));
                    }
                }
            }
        }
    }
    // Under `construction strip` a constructed element is untyped.
    assert_eq!(
        both_under("declare construction strip;", FRAMES[0], "<e><f/></e>"),
        Ok("<a{}!untyped><e{}!untyped><f{}!untyped></></></>".to_owned())
    );
    // The modes of one constructor, set by pragma, differ from those of
    // the constructor around it.
    for pragma in [
        "(# urdr:construction preserve #)",
        "(# urdr:construction strip #)",
        "(# urdr:copy-namespaces no-preserve, inherit #)",
        "(# urdr:copy-namespaces preserve, no-inherit #)",
        "(# urdr:copy-namespaces no-preserve, no-inherit #)",
    ] {
        for prolog in ["", "declare construction strip;"] {
            for frame in frames {
                for content in [
                    format!("{pragma} {{ <e xmlns:w='urn:w'><f/></e> }}"),
                    format!(
                        "{pragma} {{ {source}<e xmlns:w='urn:w'>{{ $s, $one ! <f>{{ $s/* }}</f> }}</e> }}"
                    ),
                    format!("<e>{{ {pragma} {{ $one ! <f xmlns:w='urn:w'><g/></f> }} }}</e>"),
                ] {
                    both_through(&walked, prolog, frame, &content)
                        .unwrap_or_else(|e| panic!("{prolog} {frame} with {content}: {e}"));
                }
            }
        }
    }
}

/// Content for `urdr:attributes-first`, with the answer in an element
/// `a` in no namespace: an error code, or the element written out.
const ATTRIBUTES_FIRST: &[(&str, &str)] = &[
    (
        "attribute a {1}, attribute b {2}, attribute a {3}, <c/>, 'x'",
        "<a{} @b{}=2 @a{}=3><c{}></>[x]</>",
    ),
    (
        "attribute a {1}, namespace p {'urn:p'}, attribute b {2}, 1, 2, <c/>, 'x'",
        "<a{} p=urn:p @a{}=1 @b{}=2>[1 2]<c{} p=urn:p></>[x]</>",
    ),
    // Names are compared as QNames.
    (
        "attribute a {1}, attribute {QName('urn:n', 'a')} {2}, attribute a {3}",
        "<a{} ns0=urn:n @ns0:a{urn:n}=2 @a{}=3></>",
    ),
    // The attribute replaced leaves nothing: not the prefix it would
    // have declared, and not its place.
    (
        "attribute {QName('urn:n', 'p:a')} {1}, attribute b {2}, attribute {QName('urn:n', 'q:a')} {3}",
        "<a{} q=urn:n @b{}=2 @q:a{urn:n}=3></>",
    ),
    (
        "attribute {QName('urn:n1', 'p:a')} {1}, attribute {QName('urn:n2', 'p:b')} {2}, \
         attribute {QName('urn:n1', 'p:a')} {3}",
        "<a{} ns0=urn:n1 p=urn:n2 @p:b{urn:n2}=2 @ns0:a{urn:n1}=3></>",
    ),
    // Copied attributes and constructed ones replace each other.
    (
        "let $s := <s a='1' b='2'/> return ($s/@*, attribute a {9}, <c/>)",
        "<a{} @b{}=2 @a{}=9><c{}></></>",
    ),
    (
        "let $s := <s a='1' b='2'/> return (attribute a {9}, attribute c {8}, $s/@a, $s/@b)",
        "<a{} @c{}=8 @a{}=1 @b{}=2></>",
    ),
    (
        "(), attribute a {1}, (), text { () }, attribute b {2}",
        "<a{} @a{}=1 @b{}=2></>",
    ),
    ("namespace p {'urn:p1'}, namespace p {'urn:p2'}", "XQDY0102"),
    // An attribute after another item, whatever the item leaves.
    ("<c/>, attribute a {1}", "XTDE0410"),
    ("attribute a {1}, 'x', attribute a {2}", "XTDE0410"),
    ("'', attribute a {1}", "XTDE0410"),
    ("text { '' }, attribute a {1}", "XTDE0410"),
    ("comment { 'c' }, attribute a {1}", "XTDE0410"),
    (
        "processing-instruction p { 'd' }, attribute a {1}",
        "XTDE0410",
    ),
    ("document { () }, attribute a {1}", "XTDE0410"),
    (
        "let $s := <s a='1'><t/></s> return ($s/t, $s/@a)",
        "XTDE0410",
    ),
    ("1, 2, attribute a {1}", "XTDE0410"),
    // An array is another item, and its members are not items of the
    // content: the constructor's own rules hold for them.
    ("[attribute a {1}], attribute b {2}", "XTDE0410"),
    ("[attribute a {1}], 'x'", "<a{} @a{}=1>[x]</>"),
    ("<c/>, [attribute a {1}]", "XQTY0024"),
    ("attribute a {1}, [attribute a {2}]", "XQDY0025"),
    // A namespace node is not an attribute.
    ("<c/>, namespace p {'urn:p'}", "XQTY0024"),
    ("map {}", "XQTY0105"),
    ("attribute a {1}, attribute a {2}, abs#1", "XQTY0105"),
    // One call inside another, and inside an element of the content.
    (
        "urdr:attributes-first((attribute a {1}, attribute b {1})), attribute a {2}, \
         <c>{ urdr:attributes-first((attribute a {1}, attribute a {2}, <d/>)) }</c>",
        "<a{} @b{}=1 @a{}=2><c{} @a{}=2><d{}></></></>",
    ),
    (
        "attribute a {1}, <c>{ urdr:attributes-first((<d/>, attribute a {1})) }</c>",
        "XTDE0410",
    ),
];

#[test]
fn xslt_attribute_rules_hold_in_place() {
    // The content reaches `urdr:attributes-first` three ways: as
    // constructors the walk finds, as items of a variable, and through
    // one more operator the walk goes through. Asked both ways, the
    // variable holds the function's result.
    for (content, expected) in ATTRIBUTES_FIRST {
        for call in [
            format!("urdr:attributes-first(({content}))"),
            format!("urdr:attributes-first((for $x in ({content}) return $x))"),
            format!("urdr:attributes-first((if ($one = 1) then ({content}) else ()))"),
        ] {
            let answer = both(FRAMES[0], &call);
            let answer = answer.as_deref().unwrap_or_else(|e| e);
            assert_eq!(answer, *expected, "{call}");
            for frame in [FRAMES[1], FRAMES[2], FRAMES[5], FRAMES[6]] {
                let _ = both(frame, &call);
            }
        }
    }
    // Under a document node the function is given the whole content, as
    // before; an attribute that may stay is then the constructor's error.
    assert_eq!(
        err(FRAMES[6], "urdr:attributes-first((<c/>, attribute a {1}))"),
        "XTDE0410"
    );
    assert_eq!(
        err(FRAMES[6], "urdr:attributes-first((attribute a {1}, <c/>))"),
        "XPTY0004"
    );
    // The call is the whole content of a direct constructor too.
    assert_eq!(
        run(&format!(
            "{PROLOG}local:d(<a>{{ urdr:attributes-first((attribute a {{1}}, attribute a {{2}}, 'x')) }}</a>)"
        )),
        Ok("<a{} @a{}=2>[x]</>".to_owned())
    );
}

#[test]
fn the_first_of_two_errors_under_xslt_attribute_rules() {
    // Built in place, the content is not computed whole before the
    // function sees it: of two errors, the one whose item comes first is
    // raised. (Given the whole content, the function raised `XTDE0410`
    // before the constructor saw the map, and after `fn:error` ran.)
    for (content, code) in [
        ("map {}, <c/>, attribute a {1}", "XQTY0105"),
        ("<c/>, attribute a {1}, error()", "XTDE0410"),
        ("<c/>, error(), attribute a {1}", "FOER0000"),
        (
            "namespace p {'urn:1'}, namespace p {'urn:2'}, <c/>, attribute a {1}",
            "XQDY0102",
        ),
    ] {
        let q = format!("{PROLOG}local:d(<a>{{ urdr:attributes-first(({content})) }}</a>)");
        assert_eq!(run(&q), Err(code.to_owned()), "{q}");
    }
}

#[test]
fn nodes_built_in_place_count_against_the_memory_limit() {
    let q = "count(<r>{ for $i in 1 to 200000 return <a b='{$i}'><c>{$i}</c></a> }</r>/a)";
    assert_eq!(run(q), Ok("200000".to_owned()));
    let limited = DynamicContext {
        interrupt: Interrupt::with_memory_limit(None, None, Some(1 << 20)),
        ..DynamicContext::default()
    };
    assert_eq!(run_with(q, &limited), Err("LIMT0001".to_owned()));
}

#[test]
fn content_reached_through_a_loop_is_not_built_apart() {
    // One tree for the result, not one more for each `a`. Trees other
    // tests make at the same time are counted too, so a count is only
    // ever too high: try a few times.
    let _counting = crate::counting_trees::begin();
    const N: u64 = 20_000;
    for content in [
        "if ($i mod 2 = 0) then <a b='{$i}'><c>{$i}</c></a> else ($i ! <d/>)",
        "<a>{ if ($i gt 0) then <c>{ $i ! <d/> }</c> else () }</a>",
        "(# urdr:construction preserve #) { (# urdr:xpath1-compatibility no #) { ((), <a/>) } }",
        "(# urdr:default-collation http://www.w3.org/2005/xpath-functions/collation/codepoint #) \
         { let $j := $i return <a/> }",
        "document { <a>{ $i }</a> }",
        "document { document { $i ! <a/> } }",
    ] {
        let q = format!(
            "declare namespace urdr = 'urn:urdr'; \
             count(<r>{{ for $i in 1 to {N} return {content} }}</r>/*)"
        );
        let fewest = (0..5)
            .map(|_| {
                let before = urdr_xdm::TreeId::allocated();
                assert_eq!(run(&q), Ok(N.to_string()), "{q}");
                urdr_xdm::TreeId::allocated() - before
            })
            .min()
            .unwrap();
        assert!(fewest < N / 4, "{fewest} trees for {N} elements: {q}");
    }
    // Bound to a variable first, each is a tree of its own.
    let q = format!("count(let $v := (for $i in 1 to {N} return <a/>) return <r>{{ $v }}</r>/*)");
    let before = urdr_xdm::TreeId::allocated();
    assert_eq!(run(&q), Ok(N.to_string()));
    assert!(urdr_xdm::TreeId::allocated() - before >= N);
}
