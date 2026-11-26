//! Node constructors (P1-03): direct and computed constructors, content
//! rules, copying and namespaces.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

fn run(q: &str) -> Result<String, DynamicError> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).map_err(DynamicError::from)?;
    let seq = evaluate_to_sequence(&plan, &DynamicContext::default())?;
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

/// The query's result serialized as XML.
fn xml(q: &str) -> String {
    run(q).unwrap_or_else(|e| panic!("{q}: {e}"))
}

/// The error code a query raises.
fn error(q: &str) -> String {
    match run(q) {
        Ok(v) => panic!("{q} returned {v}"),
        Err(e) => e.prefixed_code(),
    }
}

#[test]
fn direct_elements() {
    assert_eq!(xml("<a/>"), "<a/>");
    assert_eq!(
        xml("<a x='1' y=\"{1 + 1}\">t<b>{1, 2}</b>{'u'}<!--c--><?p d?></a>"),
        "<a x=\"1\" y=\"2\">t<b>1 2</b>u<!--c--><?p d?></a>"
    );
    // Atomic values are joined with spaces within one enclosed expression
    // only.
    assert_eq!(xml("<a>{1}{2}</a>"), "<a>12</a>");
    assert_eq!(xml("<a x='{1, 2}-{3}'/>"), "<a x=\"1 2-3\"/>");
    assert_eq!(xml("<a>&lt;&#x41;<![CDATA[<]]></a>"), "<a>&lt;A&lt;</a>");
}

#[test]
fn boundary_whitespace() {
    assert_eq!(xml("<a>  <b/>  {1}  </a>"), "<a><b/>1</a>");
    assert_eq!(xml("<a> x <b/></a>"), "<a> x <b/></a>");
    assert_eq!(xml("<a>&#x20;</a>"), "<a> </a>");
    assert_eq!(
        xml("declare boundary-space preserve; <a> <b/> </a>"),
        "<a> <b/> </a>"
    );
}

#[test]
fn content_is_copied() {
    // Nodes from enclosed expressions are copied: a new identity, and
    // document nodes give their children.
    assert_eq!(
        error("let $b := <b c='1'>x</b> return <a>{$b, $b/@c}</a>"),
        "err:XQTY0024"
    );
    assert_eq!(
        xml("let $b := <b c='1'>x</b> return <a>{$b/@c, $b}</a>"),
        "<a c=\"1\"><b c=\"1\">x</b></a>"
    );
    assert_eq!(xml("let $b := <b/> return (<a>{$b}</a>/b is $b)"), "false");
    assert_eq!(xml("<a>{document { <b/>, 'x' }}</a>"), "<a><b/>x</a>");
    assert_eq!(xml("<a>{[1, 2], 3}</a>"), "<a>1 2 3</a>");
}

#[test]
fn content_errors() {
    assert_eq!(error("<a>x{attribute b {1}}</a>"), "err:XQTY0024");
    assert_eq!(
        error("<a>{attribute b {1}, attribute b {2}}</a>"),
        "err:XQDY0025"
    );
    assert_eq!(error("<a>{map {}}</a>"), "err:XQTY0105");
    assert_eq!(error("document { attribute b {1} }"), "err:XPTY0004");
}

#[test]
fn computed_constructors() {
    assert_eq!(
        xml("element a { attribute b { 1 }, 'x' }"),
        "<a b=\"1\">x</a>"
    );
    assert_eq!(xml("element { 'a' } { }"), "<a/>");
    assert_eq!(
        xml("element { QName('u', 'p:a') } { }"),
        "<p:a xmlns:p=\"u\"/>"
    );
    assert_eq!(xml("document { <a/> }"), "<a/>");
    assert_eq!(xml("<a>{text { 'x', 1 }}</a>"), "<a>x 1</a>");
    assert_eq!(xml("text { () }"), "");
    assert_eq!(xml("string(text { 'x' })"), "x");
    assert_eq!(xml("<a>{comment { 'c' }}</a>"), "<a><!--c--></a>");
    assert_eq!(
        xml("<a>{processing-instruction { 'p' } { '  d' }}</a>"),
        "<a><?p d?></a>"
    );
    assert_eq!(xml("name(attribute { 'b' } { })"), "b");
    assert_eq!(xml("local-name(processing-instruction p { })"), "p");
}

#[test]
fn computed_constructor_errors() {
    assert_eq!(error("element { 'a b' } { }"), "err:XQDY0074");
    assert_eq!(error("element { 'q:a' } { }"), "err:XQDY0074");
    assert_eq!(error("element { 1 } { }"), "err:XPTY0004");
    assert_eq!(error("element { () } { }"), "err:XPTY0004");
    assert_eq!(error("element { 'xmlns:a' } { }"), "err:XQDY0074");
    assert_eq!(error("attribute { 'xmlns' } { }"), "err:XQDY0044");
    assert_eq!(error("comment { 'a--b' }"), "err:XQDY0072");
    assert_eq!(error("comment { 'a-' }"), "err:XQDY0072");
    assert_eq!(
        error("processing-instruction { 'xml' } { }"),
        "err:XQDY0064"
    );
    assert_eq!(error("processing-instruction { '1' } { }"), "err:XQDY0041");
    assert_eq!(error("processing-instruction p { '?>' }"), "err:XQDY0026");
    assert_eq!(error("namespace xmlns { 'u' }"), "err:XQDY0101");
}

#[test]
fn namespaces() {
    assert_eq!(
        xml("<p:a xmlns:p='u'><p:b/></p:a>"),
        "<p:a xmlns:p=\"u\"><p:b/></p:a>"
    );
    assert_eq!(xml("<a xmlns='u'><b/></a>/*:b/namespace-uri()"), "u");
    assert_eq!(
        xml("declare namespace p = 'u'; <a>{attribute p:x {1}}</a>"),
        "<a xmlns:p=\"u\" p:x=\"1\"/>"
    );
    assert_eq!(
        xml("element a { namespace p { 'u' }, <p:b xmlns:p='u'/> }"),
        "<a xmlns:p=\"u\"><p:b/></a>"
    );
    assert_eq!(
        xml("declare namespace p = 'u'; element { 'p:a' } { }"),
        "<p:a xmlns:p=\"u\"/>"
    );
    // Copied elements keep the namespaces in scope where they came from.
    assert_eq!(
        xml("let $b := <b xmlns:q='v'/> return <a>{$b}</a>"),
        "<a><b xmlns:q=\"v\"/></a>"
    );
    assert_eq!(
        xml("declare copy-namespaces no-preserve, inherit; \
             let $b := <b xmlns:q='v'/> return <a>{$b}</a>"),
        "<a><b/></a>"
    );
    // An element in no namespace below a default namespace undeclares it.
    assert_eq!(
        xml("<a xmlns='u'>{element { QName('', 'b') } { }}</a>"),
        "<a xmlns=\"u\"><b xmlns=\"\"/></a>"
    );
}

#[test]
fn in_scope_namespaces() {
    assert_eq!(
        xml("let $e := <p:a xmlns:p='u' xmlns='d'/> return \
             (namespace-uri-for-prefix('p', $e), \
              namespace-uri-from-QName(resolve-QName('b', $e)), \
              count(in-scope-prefixes($e)))"),
        "u d 3"
    );
    assert_eq!(
        xml("prefix-from-QName(resolve-QName('p:b', <a xmlns:p='u'/>))"),
        "p"
    );
}

/// The sorted in-scope prefixes of each element, joined with `|`.
const PREFIXES: &str = "declare function local:p($e) { \
    string-join(for $p in in-scope-prefixes($e) order by $p return $p, ' ') };";

#[test]
fn copy_namespaces_no_inherit() {
    // The copy keeps its own namespaces and undeclares its new parent's.
    assert_eq!(
        xml(&format!(
            "declare copy-namespaces preserve, no-inherit; {PREFIXES} \
             let $b := <b xmlns:q='v'/> \
             return (local:p(<a xmlns:p='u'>{{$b}}</a>/b), '|', \
                     local:p(<a xmlns:p='u'><b xmlns:q='v'/></a>/b))"
        )),
        "q xml | p q xml"
    );
    assert_eq!(
        xml(&format!(
            "declare copy-namespaces no-preserve, no-inherit; {PREFIXES} \
             let $b := <b xmlns:q='v'/> return local:p(<a xmlns:p='u'>{{$b}}</a>/b)"
        )),
        "xml"
    );
}

#[test]
fn copies_below_the_copied_node_keep_their_namespaces() {
    // `f` lacks `p` after a no-inherit copy; copying its tree again
    // (preserve, inherit) does not give it `p` back from its copied
    // ancestor, only the new parent's `r`.
    assert_eq!(
        xml(&format!(
            "{PREFIXES} \
             let $e := <e><f/></e> \
             let $t := (# urdr:copy-namespaces preserve, no-inherit #) {{ <a xmlns:p='u'>{{$e}}</a> }} \
             return (local:p($t//f), '|', local:p(<d xmlns:r='w'>{{$t}}</d>//f))"
        )),
        "xml | r xml"
    );
}

#[test]
fn copy_namespaces_pragma() {
    // `urdr:copy-namespaces` sets the mode for the constructors in its
    // body, as the prolog declaration does for the whole query.
    assert_eq!(
        xml(&format!(
            "{PREFIXES} let $b := <b xmlns:q='v'/> \
             return (local:p(((# urdr:copy-namespaces no-preserve, inherit #) {{ <a xmlns:p='u'>{{$b}}</a> }})/b), \
                     '|', local:p(<a xmlns:p='u'>{{$b}}</a>/b))"
        )),
        "p xml | p q xml"
    );
    assert_eq!(
        error("(# urdr:copy-namespaces keep #) { <a/> }"),
        "err:XQST0013"
    );
}

#[test]
fn copy_base_uri_pragma_takes_a_node_and_a_constructor() {
    assert_eq!(
        xml("let $n := <a xml:base='http://example.com/x/'><b/></a>/b \
             return string(base-uri((# urdr:copy-base-uri #) { ($n, element c { }) }))"),
        "http://example.com/x/"
    );
    assert_eq!(error("(# urdr:copy-base-uri #) { <a/> }"), "err:XQST0013");
    assert_eq!(
        error("(# urdr:copy-base-uri #) { (<a/>, <b/>) }"),
        "err:XQST0013"
    );
}

#[test]
fn enclosing_declarations_and_fixup() {
    // Declarations of enclosing direct constructors are in scope for an
    // element built in an enclosed expression.
    assert_eq!(
        xml(&format!(
            "{PREFIXES} <a xmlns:p='u'>{{local:p(<b/>), '|', local:p(element c {{}})}}</a>/string()"
        )),
        "p xml | p xml"
    );
    // For the child of a document node too (XQuery 3.1, section 3.9.4):
    // the document node between them is not an element constructor.
    assert_eq!(
        xml(&format!(
            "{PREFIXES} <a xmlns:p='u'>{{local:p(document {{ <b/> }}/b), '|', \
             local:p(document {{ element c {{}} }}/c), '|', \
             local:p(document {{ <b xmlns:p='v'><c/></b> }}/b/c)}}</a>/string()"
        )),
        "p xml | p xml | p xml"
    );
    // A binding namespace fixup made for the parent's attribute is not
    // inherited by a nested element.
    assert_eq!(
        xml(&format!(
            "declare namespace a = 'u1'; declare namespace b = 'u2'; {PREFIXES} \
             <e a:x='1' b:x='2'><a:n/></e>/(local:p(.), '|', local:p(a:n))"
        )),
        "a b xml | a xml"
    );
}

#[test]
fn namespace_nodes_and_element_names() {
    // A namespace node may take the prefix fixup chose for the name: the
    // name gets another prefix.
    assert_eq!(
        xml(
            "let $r := element { QName('u2', 'p:e') } { namespace p { 'u1' } } \
             return (prefix-from-QName(node-name($r)) != 'p', namespace-uri-for-prefix('p', $r))"
        ),
        "true u1"
    );
    // An element built into a parent whose name fixup bound the default
    // namespace may bind it again with a namespace node.
    assert_eq!(
        xml(
            "namespace-uri-for-prefix('', element { QName('u1', 'a') } { \
               element { QName('u2', 'b:b') } { namespace { '' } { 'u1' } } }/*)"
        ),
        "u1"
    );
    // Once a namespace node binds the prefix fixup chose for the name,
    // another binding of that prefix conflicts.
    assert_eq!(
        error("element { QName('u1', 'p:e') } { namespace p { 'u1' }, namespace p { 'u2' } }"),
        "err:XQDY0102"
    );
    // A default namespace on an element in no namespace is an error.
    assert_eq!(
        error("element e { namespace { '' } { 'u' } }"),
        "err:XQDY0102"
    );
    // A namespaced attribute with no element still gets a prefix.
    assert_eq!(
        xml(
            "string-length(prefix-from-QName(node-name(attribute { QName('u', 'a') } { () }))) > 0"
        ),
        "true"
    );
    // xml:id values are whitespace-collapsed.
    assert_eq!(xml("<e xml:id=' a  b '/>"), "<e xml:id=\"a b\"/>");
}
