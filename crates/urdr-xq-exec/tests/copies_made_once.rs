//! `base transform with {}` in the content of a constructor: each node
//! of `base` is copied into the open node once, where there used to be
//! a copy of the node as a tree of its own and then a copy of that copy
//! (`xsl:copy-of` is written that way). The nodes, their namespaces,
//! types, ID properties and base URIs and the errors must be those of
//! the two copies, so each case here is asked both ways: with the
//! expression where the walk reaches it, and with its value read from a
//! variable, which is the copy that is then copied.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;

use urdr_xdm::NodeHandle;
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xml_validate::xsd::{self, Schema};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::{LowerOptions, lower_with};
use urdr_xq_syntax::{Language, Version};

const SCHEMA: &str = r#"
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:t" xmlns:t="urn:t" elementFormDefault="qualified">
  <xs:simpleType name="small">
    <xs:restriction base="xs:integer"><xs:maxInclusive value="9"/></xs:restriction>
  </xs:simpleType>
  <xs:complexType name="pair">
    <xs:sequence><xs:element name="a" type="t:small"/></xs:sequence>
    <xs:attribute name="k" type="t:small"/>
    <xs:attribute name="q" type="xs:QName"/>
  </xs:complexType>
  <xs:element name="head" type="t:pair"/>
  <xs:element name="list">
    <xs:complexType>
      <xs:sequence><xs:element ref="t:head" maxOccurs="unbounded"/></xs:sequence>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

/// A validated document: typed elements and attributes, one of them a
/// QName, namespaces declared at two levels, a comment and a
/// processing instruction.
const TYPED: &str = r#"<list xmlns="urn:t" xmlns:z="urn:z"><head k="1" q="z:n"><a>1</a></head><!-- c --><?p d?><head xmlns:y="urn:y" k="2"><a>2</a></head></list>"#;

/// A document whose DTD makes attributes IDs and IDREFs.
const IDS: &str = "<!DOCTYPE r [<!ATTLIST e id ID #IMPLIED ref IDREF #IMPLIED>]>\
                   <r><e id='a'/><e id='b' ref='a' xml:id='x'>text</e><e ref='b'/></r>";

/// `local:d` writes an item out with everything a copy could get wrong:
/// each element's name, its type, its base URI, its in-scope namespaces
/// and its attributes with their types in order, then its children.
const DESCRIBE: &str = "
declare variable $one := (1, 2)[. lt 2];
declare function local:d($n as item()) as xs:string {
  typeswitch ($n)
  case document-node() return concat('doc(', string-join($n/node() ! local:d(.), ''), ')')
  case element() return concat(
    '<', name($n), '{', namespace-uri($n), '}',
    if ($n instance of element(*, xs:untyped)) then '!untyped' else '',
    if ($n instance of element(*, t:pair)) then '!pair' else '',
    if ($n instance of element(*, t:small)) then '!small' else '',
    '^', base-uri($n),
    string-join(
      for $p in in-scope-prefixes($n)[. ne 'xml'] order by $p
      return concat(' ', $p, '=', namespace-uri-for-prefix($p, $n)), ''),
    string-join($n/@* ! concat(' @', name(.), '{', namespace-uri(.), '}',
      if (. instance of attribute(*, t:small)) then '!small' else '',
      if (. instance of attribute(*, xs:QName)) then '!qname' else '',
      if (. instance of attribute(*, xs:untypedAtomic)) then '' else '!typed',
      '=', .), ''),
    '>', string-join($n/node() ! local:d(.), ''), '</>')
  case attribute() return concat('@', name($n), '=', $n)
  case text() return concat('[', $n, ']')
  case comment() return concat('<!--', $n, '-->')
  case processing-instruction() return concat('<?', name($n), ' ', $n, '?>')
  case namespace-node() return concat('ns ', name($n), '=', $n)
  default return concat('=', string($n))
};
";

/// The two ways a query is run: its body as it is, and the body of a
/// declared function, which runs from its prepared steps. `{}` stands
/// for the expression, in which `$d` is the document.
const WAYS: [&str; 2] = [
    "let $d := (/) return {}",
    "declare function local:f($d) { {} }; local:f(/)",
];

/// How the host has copies made: whether a copy clause follows the
/// construction mode, and whether a copy that loses its types keeps the
/// ID properties (XSLT sets both, XQuery neither).
#[derive(Debug, Clone, Copy)]
struct Host {
    typed_copy_clauses: bool,
    strip_keeps_ids: bool,
}

const XQUERY: Host = Host {
    typed_copy_clauses: false,
    strip_keeps_ids: false,
};

const XSLT: Host = Host {
    typed_copy_clauses: true,
    strip_keeps_ids: true,
};

const HOSTS: [Host; 4] = [
    XQUERY,
    XSLT,
    Host {
        typed_copy_clauses: true,
        strip_keeps_ids: false,
    },
    Host {
        typed_copy_clauses: false,
        strip_keeps_ids: true,
    },
];

fn schema() -> Arc<Schema> {
    let doc = parse_tree(SCHEMA.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle();
    Arc::new(xsd::load(&[doc]).unwrap())
}

/// The validated document, with a base URI of its own.
fn typed(schema: &Schema) -> NodeHandle {
    let options = ParseOptions {
        base_uri: Some("http://example.com/source/doc.xml"),
        ..ParseOptions::default()
    };
    let doc = parse_tree(TYPED.as_bytes(), options).unwrap().root_handle();
    xsd::validate(schema, &doc).unwrap()
}

fn ids() -> NodeHandle {
    parse_tree(IDS.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle()
}

/// Runs `q` for `host` with `doc` as the context item: the result as
/// text, or the error code.
fn run(q: &str, host: Host, schema: &Arc<Schema>, doc: &NodeHandle) -> Result<String, String> {
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.schema = Some(Arc::clone(schema));
    ctx.update = true;
    ctx.namespaces.push(("t".into(), "urn:t".into()));
    let program = analyze_program(q, &ctx, &NoModules).map_err(|e| e.code().to_owned())?;
    let namespaces = [("t".to_owned(), "urn:t".to_owned())];
    let plan = lower_with(
        &program.main,
        &LowerOptions {
            namespaces: &namespaces,
            schemas: &program.schemas,
            base_uri: Some("http://example.com/static/"),
            typed_copy_clauses: host.typed_copy_clauses,
            strip_keeps_ids: host.strip_keeps_ids,
            ..LowerOptions::default()
        },
    )
    .map_err(|e| e.to_string())?;
    let dc = DynamicContext {
        context_item: Some(doc.clone().into()),
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc).map_err(|e| e.code.to_string())?;
    Ok(serialize(&seq, &Params::for_method(Method::Text)).unwrap())
}

/// The copy of `source` written where `{}` stands in `content`, and its
/// value read from a variable there. `wrap` is what stands around the
/// copy expression, with `{}` for it: a pragma, or nothing.
fn two(content: &str, source: &str, wrap: &str) -> [String; 2] {
    let copy = wrap.replace("{}", &format!("({source}) transform with {{}}"));
    // The variable is read twice, so that it is a value however the
    // query is planned.
    let held = format!("(let $n := {copy} return (count($n)[. lt 0], $n))");
    [format!("({copy})"), held].map(|c| content.replace("{}", &c))
}

/// The two queries of [`two`] under `prolog`, run one `way`, each
/// result written out by `local:d`.
fn both(
    (prolog, way, host): (&str, &str, Host),
    (content, source, wrap): (&str, &str, &str),
    schema: &Arc<Schema>,
    doc: &NodeHandle,
) -> [Result<String, String>; 2] {
    two(content, source, wrap).map(|c| {
        let body = format!("string-join(({c}) ! local:d(.), '|')");
        let q = format!("{prolog}{DESCRIBE}{}", way.replace("{}", &body));
        run(&q, host, schema, doc)
    })
}

/// Nodes to copy, of every kind, typed and untyped, one and several.
const SOURCES: &[&str] = &[
    "$d/*",
    "$d/*/*[2]",
    "$d//t:a",
    "$d",
    "$d//@k",
    "$d/*/*[1]/@q",
    "($d//@k)[1], $d//t:a",
    "$d//text()",
    "$d//comment(), $d//processing-instruction()",
    "<p:e xmlns:p='urn:p' xmlns:q='urn:q' a='1' xml:id='i'><p:k/><j xmlns:p='urn:p2'/></p:e>",
    "<e xmlns:w='urn:w' xmlns='urn:dd'><f b='2'><g/></f></e>/*",
    "document { <e xml:base='http://example.com/other/'><f/></e>, 'x' }",
    "text { 'a' }, text { 'b' }, text { '' }",
    "namespace p { 'urn:p' }",
    "attribute a { 1 }, attribute b { 2 }",
    "()",
];

/// Constructors with `{}` in their content, reached through what the
/// walk goes through.
const CONTENTS: &[&str] = &[
    "<e>{{}}</e>",
    "<e a='1'>{{}}<c/></e>",
    "<e>{1, {}, 2}</e>",
    "<p:e xmlns:p='urn:other' xmlns='urn:dflt'>{{}}</p:e>",
    "element e { {}, {} }",
    "<e>{urdr:attributes-first(({}, attribute z { 1 }, <c/>))}</e>",
    "<e>{for $i in 1 to 2 return if ($i = 2) then {} else ()}</e>",
    "<e>{$one ! {}, 'x'}</e>",
    "<e><c/>{{}}</e>",
    "document { {} }",
    "document { <e>{{}}</e> }",
    "<r>{1, <e>{2, <f>{{}}</f>, 3}</e>, 4}</r>",
    // As `xsl:copy-of` is written.
    "<e>{($d//t:a, 1, $d/*/@*) ! (if (. instance of node()) then {} else .)}</e>",
    // No constructor: the copies are the value.
    "{}",
];

#[test]
fn one_copy_is_what_the_two_copies_were() {
    let schema = schema();
    let doc = typed(&schema);
    let mut built = 0;
    for host in [XQUERY, XSLT] {
        for way in WAYS {
            for source in SOURCES {
                for content in CONTENTS {
                    let [direct, held] =
                        both(("", way, host), (content, source, "{}"), &schema, &doc);
                    assert_eq!(direct, held, "{content} with {source} in {way}, {host:?}");
                    built += usize::from(direct.is_ok());
                }
            }
        }
    }
    // Some cases fail, both ways alike (an attribute after a child, a
    // namespace bound twice); most of them build their nodes.
    assert!(built >= 600, "{built} cases built their nodes");
}

#[test]
fn the_copy_keeps_what_the_modes_of_both_copies_keep() {
    let schema = schema();
    let doc = typed(&schema);
    let sources = [SOURCES[0], SOURCES[4], SOURCES[5], SOURCES[9], SOURCES[10]];
    let contents = [CONTENTS[0], CONTENTS[3], CONTENTS[10], CONTENTS[12]];
    let mut n = 0;
    let mut built = 0;
    for host in HOSTS {
        for construction in ["strip", "preserve"] {
            for namespaces in [
                "preserve, inherit",
                "no-preserve, inherit",
                "preserve, no-inherit",
                "no-preserve, no-inherit",
            ] {
                let prolog = format!(
                    "declare construction {construction}; declare copy-namespaces {namespaces};"
                );
                for wrap in [
                    "{}",
                    "(# urdr:construction strip #) { {} }",
                    "(# urdr:construction preserve #) { {} }",
                    "(# urdr:copy-namespaces preserve, inherit #) { {} }",
                    "(# urdr:copy-namespaces no-preserve, inherit #) { {} }",
                    "(# urdr:copy-namespaces preserve, no-inherit #) { {} }",
                    "(# urdr:construction strip #) { (# urdr:copy-namespaces preserve, inherit #) { {} } }",
                ] {
                    for source in sources {
                        for content in contents {
                            // The ways in turn: there are many modes.
                            n += 1;
                            let way = WAYS[n % 2];
                            let [direct, held] =
                                both((&prolog, way, host), (content, source, wrap), &schema, &doc);
                            assert_eq!(
                                direct, held,
                                "{content} with {source} in {wrap} under {prolog} in {way}, {host:?}"
                            );
                            built += usize::from(direct.is_ok());
                        }
                    }
                }
            }
        }
    }
    assert!(built * 2 >= n, "{built} of {n} cases built their nodes");
}

#[test]
fn the_types_are_those_the_modes_leave() {
    // What the comparisons above compare, written out for the modes
    // `xsl:copy-of` meets: a typed element copied into an element whose
    // constructor keeps types.
    let schema = schema();
    let doc = typed(&schema);
    let copied = |host: Host, wrap: &str| {
        let [direct, held] = both(
            ("", WAYS[0], host),
            ("<e>{{}}</e>/*", "$d/*/*[1]", wrap),
            &schema,
            &doc,
        );
        assert_eq!(direct, held, "{wrap}, {host:?}");
        direct.unwrap()
    };
    let typed = "<head{urn:t}!pair^http://example.com/static/ =urn:t z=urn:z \
                 @k{}!small!typed=1 @q{}!qname!typed=z:n><a{urn:t}!small^http://example.com/static/ \
                 =urn:t z=urn:z>[1]</></>";
    let untyped = "<head{urn:t}!untyped^http://example.com/static/ =urn:t z=urn:z \
                   @k{}=1 @q{}=z:n><a{urn:t}!untyped^http://example.com/static/ \
                   =urn:t z=urn:z>[1]</></>";
    assert_eq!(copied(XSLT, "{}"), typed);
    assert_eq!(
        copied(XSLT, "(# urdr:construction preserve #) { {} }"),
        typed
    );
    assert_eq!(
        copied(XSLT, "(# urdr:construction strip #) { {} }"),
        untyped
    );
    // The copy of a copy clause in XQuery is untyped whatever the mode.
    assert_eq!(copied(XQUERY, "{}"), untyped);
    assert_eq!(
        copied(XQUERY, "(# urdr:construction preserve #) { {} }"),
        untyped
    );
}

#[test]
fn the_copy_keeps_the_ids_both_copies_keep() {
    let schema = schema();
    let doc = ids();
    let mut answers = Vec::new();
    for host in HOSTS {
        for construction in ["strip", "preserve"] {
            for wrap in [
                "{}",
                "(# urdr:construction strip #) { {} }",
                "(# urdr:construction preserve #) { {} }",
            ] {
                for way in WAYS {
                    let [direct, held] = two("document { <w>{{}}</w> }", "$d/*", wrap).map(|c| {
                        let body = format!(
                            "let $r := {c} return (count(id('a', $r)), count(id('a b', $r)), \
                                 count(id('x', $r)), count(idref('a', $r)), count(idref('b', $r)), \
                                 id('b', $r)/string(), count($r//e))"
                        );
                        let q = format!(
                            "declare construction {construction}; {}",
                            way.replace("{}", &body)
                        );
                        run(&q, host, &schema, &doc)
                    });
                    assert_eq!(
                        direct, held,
                        "{wrap} under construction {construction} in {way}, {host:?}"
                    );
                    answers.push(direct.unwrap());
                }
            }
        }
    }
    // Some modes keep the IDs of the DTD and some keep `xml:id` only.
    assert!(
        answers.iter().any(|a| a == "1 2 1 1 1 text 3"),
        "{answers:?}"
    );
    assert!(answers.iter().any(|a| a == "0 0 1 0 0 3"), "{answers:?}");
}

#[test]
fn what_is_not_a_node_fails_before_anything_is_added() {
    let schema = schema();
    let doc = typed(&schema);
    for host in [XQUERY, XSLT] {
        for way in WAYS {
            for (content, source, code) in [
                // Not nodes only.
                ("<e>{{}}</e>", "1", "XUTY0013"),
                ("<e>{{}}</e>", "$d/*, 'x'", "XUTY0013"),
                ("<e>{{}}</e>", "'x', $d/*", "XUTY0013"),
                // The attribute before the string could not be added
                // either; that the string is no node is found first.
                ("<e><c/>{{}}</e>", "attribute a { 1 }, 'x'", "XUTY0013"),
                ("document { {} }", "attribute a { 1 }, 'x'", "XUTY0013"),
                // After other content of the element.
                ("<e><c/>{{}}</e>", "$d//@k", "XQTY0024"),
                ("<e>{'x', {}}</e>", "attribute a { 1 }", "XQTY0024"),
                ("<e>{{}}</e>", "$d/*, ($d//@k)[1]", "XQTY0024"),
                // In a document node.
                ("document { {} }", "attribute a { 1 }", "XPTY0004"),
                (
                    "<e>{document { {} }}</e>",
                    "namespace p { 'urn:p' }",
                    "XPTY0004",
                ),
                // A prefix bound to two namespaces on one element.
                (
                    "<e xmlns:p='urn:other'>{{}}</e>",
                    "namespace p { 'urn:p' }",
                    "XQDY0102",
                ),
                // The same attribute twice.
                ("<e>{{}}</e>", "$d//@k", "XQDY0025"),
            ] {
                let [direct, held] = both(("", way, host), (content, source, "{}"), &schema, &doc);
                assert_eq!(direct, held, "{content} with {source} in {way}, {host:?}");
                assert_eq!(
                    direct,
                    Err(code.to_owned()),
                    "{content} with {source} in {way}, {host:?}"
                );
            }
        }
    }
    // A QName that would lose its namespaces: the attribute copied on its
    // own keeps its type only where both copies keep types.
    for (host, code) in [(XSLT, Err("XQTY0086".to_owned())), (XQUERY, Ok(()))] {
        for way in WAYS {
            let [direct, held] = both(
                ("", way, host),
                ("<e>{{}}</e>", "$d/*/*[1]/@q", "{}"),
                &schema,
                &doc,
            );
            assert_eq!(direct, held, "in {way}, {host:?}");
            assert_eq!(direct.map(|_| ()), code, "in {way}, {host:?}");
        }
    }
}

#[test]
fn a_copy_into_an_open_node_makes_no_tree_of_its_own() {
    // One tree for each `e`, and none for the copy that is copied into
    // it. The trees are those this thread made, whatever other tests
    // make meanwhile.
    const N: u64 = 2_000;
    let schema = schema();
    let doc = typed(&schema);
    let trees = |way: &str, host: Host, content: &str| {
        let q = way.replace(
            "{}",
            &format!("count(for $i in 1 to {N} return <e>{{{content}}}</e>)"),
        );
        let before = urdr_xdm::TreeId::made_here();
        assert_eq!(run(&q, host, &schema, &doc), Ok(N.to_string()), "{q}");
        urdr_xdm::TreeId::made_here() - before
    };
    for host in [XQUERY, XSLT] {
        for way in WAYS {
            for copy in [
                "$d/* transform with {}",
                // As `xsl:copy-of` is written.
                "$d/* ! (if (. instance of node()) then (. transform with {}) else .)",
                "(# urdr:construction strip #) { $d/* transform with {} }",
            ] {
                let direct = trees(way, host, copy);
                assert!(
                    direct < N + 8,
                    "{direct} trees for {N} elements with {copy} in {way}, {host:?}"
                );
            }
            let held = trees(
                way,
                host,
                "let $n := $d/* transform with {} return ($n, count($n)[. lt 0])",
            );
            assert!(
                held >= 2 * N,
                "{held} trees for {N} elements in {way}, {host:?}"
            );
        }
    }
}
