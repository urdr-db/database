//! SA-06: queries that name the types and declarations of the in-scope
//! schema definitions: casts, constructor functions, sequence types,
//! `element(N, T)` and `schema-element(N)`.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;

use urdr_xdm::Item;
use urdr_xml_parse::{ParseOptions, parse_tree};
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
  <xs:simpleType name="tiny">
    <xs:restriction base="t:small"><xs:maxInclusive value="3"/></xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="smalls"><xs:list itemType="t:small"/></xs:simpleType>
  <xs:simpleType name="either"><xs:union memberTypes="xs:date t:small"/></xs:simpleType>
  <xs:simpleType name="dates"><xs:union memberTypes="xs:date"/></xs:simpleType>
  <xs:simpleType name="names"><xs:union memberTypes="xs:NCName xs:QName"/></xs:simpleType>
  <xs:simpleType name="code">
    <xs:restriction base="xs:string"><xs:pattern value="[A-Z]{2}"/></xs:restriction>
  </xs:simpleType>
  <xs:complexType name="pair">
    <xs:sequence><xs:element name="a" type="t:small"/></xs:sequence>
  </xs:complexType>
  <xs:element name="head" type="t:pair"/>
  <xs:element name="member" type="t:pair" substitutionGroup="t:head"/>
  <xs:element name="other" type="t:pair"/>
  <xs:element name="ghost" type="t:pair" abstract="true" substitutionGroup="t:head"/>
  <xs:element name="box">
    <xs:complexType>
      <xs:sequence><xs:element name="ghost" type="t:pair"/></xs:sequence>
    </xs:complexType>
  </xs:element>
  <xs:element name="list">
    <xs:complexType>
      <xs:sequence>
        <xs:element ref="t:head" maxOccurs="unbounded"/>
        <xs:element ref="t:other"/>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

const DOC: &str = r#"<list xmlns="urn:t"><head><a>1</a></head><member><a>2</a></member><other><a>3</a></other></list>"#;

fn schema() -> Arc<Schema> {
    let doc = parse_tree(SCHEMA.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle();
    Arc::new(xsd::load(&[doc]).unwrap())
}

/// Runs `q` with the test schema in scope and the validated test
/// document as context item, giving its result as text or its error code.
fn run(q: &str) -> String {
    let schema = schema();
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.schema = Some(Arc::clone(&schema));
    ctx.namespaces.push(("t".into(), "urn:t".into()));
    let program = match analyze_program(q, &ctx, &NoModules) {
        Ok(p) => p,
        Err(e) => return e.code().to_owned(),
    };
    let namespaces = [("t".to_owned(), "urn:t".to_owned())];
    let plan = match lower_with(
        &program.main,
        &LowerOptions {
            namespaces: &namespaces,
            schemas: &program.schemas,
            ..LowerOptions::default()
        },
    ) {
        Ok(p) => p,
        Err(e) => return e.to_string(),
    };
    let doc = parse_tree(DOC.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle();
    let doc = xsd::validate(&schema, &doc).unwrap();
    let dc = DynamicContext {
        context_item: Some(Item::Node(doc)),
        ..DynamicContext::default()
    };
    match evaluate_to_sequence(&plan, &dc) {
        Ok(seq) => seq
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => urdr_xsd_types::to_string(a),
                _ => "?".into(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Err(e) => e.prefixed_code().trim_start_matches("err:").to_owned(),
    }
}

#[test]
fn casts_check_facets() {
    assert_eq!(run("'7' cast as t:small"), "7");
    assert_eq!(run("'12' cast as t:small"), "FORG0001");
    assert_eq!(run("7 cast as t:small"), "7");
    assert_eq!(run("7.0 cast as t:small"), "7");
    assert_eq!(run("true() cast as t:small"), "1");
    assert_eq!(run("current-date() cast as t:small"), "XPTY0004");
    assert_eq!(run("'12' castable as t:small"), "false");
    assert_eq!(run("() cast as t:small?"), "");
    assert_eq!(run("'AB' cast as t:code"), "AB");
    assert_eq!(run("'ab' castable as t:code"), "false");
}

#[test]
fn cast_values_carry_their_type() {
    assert_eq!(run("('3' cast as t:small) instance of t:small"), "true");
    assert_eq!(run("('3' cast as t:tiny) instance of t:small"), "true");
    assert_eq!(run("('3' cast as t:small) instance of t:tiny"), "false");
    assert_eq!(run("('3' cast as t:small) instance of xs:integer"), "true");
    assert_eq!(run("3 instance of t:small"), "false");
}

#[test]
fn constructor_functions_and_references() {
    assert_eq!(run("t:small('4') + 1"), "5");
    assert_eq!(run("t:small(())"), "");
    assert_eq!(run("t:small#1('5')"), "5");
    assert_eq!(run("('1', '2') ! t:tiny(.)"), "1 2");
    assert_eq!(run("t:tiny('5')"), "FORG0001");
}

#[test]
fn lists_and_unions() {
    assert_eq!(run("count('1 2 3' cast as t:smalls)"), "3");
    assert_eq!(run("'1 12' castable as t:smalls"), "false");
    assert_eq!(run("'2024-01-02' cast as t:either"), "2024-01-02");
    assert_eq!(
        run("('2024-01-02' cast as t:either) instance of xs:date"),
        "true"
    );
    assert_eq!(run("('7' cast as t:either) instance of t:either"), "true");
    assert_eq!(run("xs:date('2024-01-02') instance of t:either"), "true");
    assert_eq!(run("'x' castable as t:either"), "false");
}

#[test]
fn union_casts_keep_member_values() {
    // A value of a member type is returned unchanged.
    assert_eq!(
        run("(xs:QName('t:a') cast as t:names) instance of xs:QName"),
        "true"
    );
    // A QName keeps its own namespace, whatever its prefix is bound to.
    assert_eq!(
        run("namespace-uri-from-QName(node-name(<p:a xmlns:p='urn:p'/>) cast as t:names)"),
        "urn:p"
    );
    assert_eq!(
        run("node-name(<p:a xmlns:p='urn:p'/>) castable as t:names"),
        "true"
    );
}

#[test]
fn constructor_functions_of_schema_types_are_function_items() {
    assert_eq!(run("function-lookup(xs:QName('t:small'), 1)('4')"), "4");
    assert_eq!(
        run("function-name(t:small#1) eq xs:QName('t:small')"),
        "true"
    );
    assert_eq!(
        run("count(function-lookup(xs:QName('t:smalls'), 1)('1 2'))"),
        "2"
    );
    // Their signatures: T? for an atomic or union type, the item type for
    // a list type.
    assert_eq!(
        run("t:either#1 instance of function(xs:anyAtomicType?) as t:either?"),
        "true"
    );
    assert_eq!(
        run("t:smalls#1 instance of function(xs:string) as t:small*"),
        "true"
    );
    assert_eq!(run("empty(function-lookup(xs:QName('t:nope'), 1))"), "true");
}

#[test]
fn union_types_in_function_types() {
    // A union whose members are all members of another is its subtype.
    assert_eq!(
        run("declare function local:f($a as t:either) { 1 }; \
             local:f#1 instance of function(t:dates) as item()*"),
        "true"
    );
    assert_eq!(
        run("declare function local:f($a as t:dates) { 1 }; \
             local:f#1 instance of function(t:either) as item()*"),
        "false"
    );
    // An untyped value does not convert to a namespace-sensitive union.
    assert_eq!(
        run("(function() as t:names { xs:untypedAtomic('a') })()"),
        "XPTY0117"
    );
}

#[test]
fn element_type_and_schema_element_tests() {
    assert_eq!(run("count(//element(*, t:pair))"), "3");
    assert_eq!(run("count(//schema-element(t:head))"), "2");
    assert_eq!(run("count(//schema-element(t:other))"), "1");
    assert_eq!(run("count(//element(*, t:small))"), "3");
    assert_eq!(
        run("/t:list/t:head instance of schema-element(t:head)"),
        "true"
    );
    assert_eq!(
        run("/t:list/t:other instance of schema-element(t:head)"),
        "false"
    );
    assert_eq!(
        run(". instance of document-node(schema-element(t:list))"),
        "true"
    );
}

#[test]
fn untyped_nodes_do_not_match_schema_types() {
    assert_eq!(
        run("<t:head><t:a>1</t:a></t:head> instance of schema-element(t:head)"),
        "false"
    );
    assert_eq!(run("<a/> instance of element(*, t:pair)"), "false");
}

#[test]
fn validate_expression() {
    let head = "<t:head><t:a>4</t:a></t:head>";
    assert_eq!(
        run(&format!(
            "validate {{ {head} }} instance of schema-element(t:head)"
        )),
        "true"
    );
    assert_eq!(
        run(&format!(
            "data((validate {{ {head} }})/t:a) instance of t:small"
        )),
        "true"
    );
    assert_eq!(run(&format!("data((validate {{ {head} }})/t:a) + 1")), "5");
    assert_eq!(
        run("validate { <t:head><t:a>12</t:a></t:head> }"),
        "XQDY0027"
    );
    assert_eq!(run("validate strict { <x/> }"), "XQDY0084");
    assert_eq!(
        run("validate strict { <x xsi:type='t:pair'><t:a>1</t:a></x> }"),
        "XQDY0084"
    );
    assert_eq!(
        run("validate lax { <x/> } instance of element(x, xs:anyType)"),
        "true"
    );
    assert_eq!(
        run(
            "validate type t:pair { <t:other><t:a>1</t:a></t:other> } instance of element(*, t:pair)"
        ),
        "true"
    );
    assert_eq!(run("validate { 1 }"), "XQTY0030");
    assert_eq!(
        run("validate { document { <t:head/>, <t:head/> } }"),
        "XQDY0061"
    );
    // A new node, without the operand's parent.
    assert_eq!(run("empty((validate { /t:list/t:head })/..)"), "true");
    assert_eq!(
        run("validate { . } instance of document-node(schema-element(t:list))"),
        "true"
    );
    assert_eq!(run("validate type t:nothing { <a/> }"), "XQST0104");
}

#[test]
fn typed_node_tests_are_subtypes_by_derivation() {
    // `t:tiny` derives from `t:small`, so a function that takes any
    // `element(*, t:small)` also takes every `element(*, t:tiny)`.
    assert_eq!(
        run("function($e as element(*, t:small)) { 1 } \
             instance of function(element(*, t:tiny)) as item()*"),
        "true"
    );
    assert_eq!(
        run("function($e as element(*, t:tiny)) { 1 } \
             instance of function(element(*, t:small)) as item()*"),
        "false"
    );
    assert_eq!(
        run("function($e as attribute(*, t:small)) { 1 } \
             instance of function(attribute(*, t:tiny)) as item()*"),
        "true"
    );
}

#[test]
fn abstract_members_are_not_in_the_substitution_group() {
    // A local `t:ghost` has the type of the abstract global `t:ghost`, a
    // member of `t:head`'s group, but only actual members count (W3C bug
    // 10207). The head itself is matched by its name.
    let ghost = "(validate { <t:box><t:ghost><t:a>1</t:a></t:ghost></t:box> })/t:ghost";
    assert_eq!(
        run(&format!("{ghost} instance of schema-element(t:head)")),
        "false"
    );
    assert_eq!(
        run(&format!("{ghost} instance of schema-element(t:ghost)")),
        "true"
    );
}

#[test]
fn urdr_validate_validates_as_xslt_does() {
    // An attribute on its own, against a type.
    assert_eq!(
        run("data(urdr:validate(attribute a { '7' }, 'Q{urn:t}small')) instance of t:small"),
        "true"
    );
    assert_eq!(
        run("urdr:validate(attribute a { '17' }, 'Q{urn:t}small')"),
        "XQDY0027"
    );
    // The `xml:` attributes are declared in every schema.
    assert_eq!(
        run(
            "data(urdr:validate(attribute xml:space { 'preserve' }, 'strict')) instance of xs:NCName"
        ),
        "true"
    );
    // An element: strict needs a declaration.
    assert_eq!(run("urdr:validate(<t:nothing/>, 'strict')"), "XQDY0084");
    assert_eq!(
        run(
            "urdr:validate(<t:head><t:a>1</t:a></t:head>, 'strict') instance of schema-element(t:head)"
        ),
        "true"
    );
    assert_eq!(run("urdr:validate(text { 'x' }, 'lax')"), "XPTY0004");
    // `xs:untypedAtomic` is no type of a schema: the element is valid
    // as an `xs:string` and annotated `xs:untypedAtomic`.
    let untyped = "urdr:validate(<e>abcd</e>, 'Q{http://www.w3.org/2001/XMLSchema}untypedAtomic')";
    assert_eq!(
        run(&format!(
            "{untyped} ! (. instance of element(*, xs:untypedAtomic), data(.) instance of xs:untypedAtomic, string(.))"
        )),
        "true true abcd"
    );
    assert_eq!(
        run("urdr:validate(<e><f/></e>, 'Q{http://www.w3.org/2001/XMLSchema}untypedAtomic')"),
        "XQDY0027"
    );
}

#[test]
fn construction_pragma_chooses_the_mode() {
    let typed = "(validate { <t:head><t:a>1</t:a></t:head> })/t:a";
    assert_eq!(
        run(&format!(
            "((# urdr:construction preserve #) {{ <x>{{ {typed} }}</x> }})/t:a instance of element(*, t:small)"
        )),
        "true"
    );
    assert_eq!(
        run(&format!(
            "((# urdr:construction strip #) {{ <x>{{ {typed} }}</x> }})/t:a instance of element(*, xs:untyped)"
        )),
        "true"
    );
    assert!(run("(# urdr:construction never #) { 1 }").starts_with("err:XQST0013"));
}

/// Runs `q` with no schema in scope, the test schema among the host's
/// schemas for validation when `host` is true, giving its result as text
/// or its error code.
fn run_with_host_schema(q: &str, host: bool) -> String {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let program = match analyze_program(q, &ctx, &NoModules) {
        Ok(p) => p,
        Err(e) => return e.code().to_owned(),
    };
    let plan = match lower_with(
        &program.main,
        &LowerOptions {
            schemas: &program.schemas,
            ..LowerOptions::default()
        },
    ) {
        Ok(p) => p,
        Err(e) => return e.to_string(),
    };
    let dc = DynamicContext {
        validation_schemas: if host { vec![schema()] } else { Vec::new() },
        ..DynamicContext::default()
    };
    match evaluate_to_sequence(&plan, &dc) {
        Ok(seq) => seq
            .iter()
            .map(|i| match i {
                Item::Atomic(a) => urdr_xsd_types::to_string(a),
                _ => "?".into(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        Err(e) => e.prefixed_code().trim_start_matches("err:").to_owned(),
    }
}

#[test]
fn validate_falls_back_to_the_hosts_schemas() {
    let head = "<t:head xmlns:t='urn:t'><t:a>4</t:a></t:head>";
    let typed = format!("data((validate {{ {head} }})/*:a) + 1");
    assert_eq!(run_with_host_schema(&typed, true), "5");
    assert_eq!(run_with_host_schema(&typed, false), "XQDY0084");
    assert_eq!(
        run_with_host_schema(
            "validate { <t:head xmlns:t='urn:t'><t:a>12</t:a></t:head> }",
            true
        ),
        "XQDY0027"
    );
    assert_eq!(
        run_with_host_schema("validate strict { <x/> }", true),
        "XQDY0084"
    );
    // `xsi:type` names a type of the host's schemas.
    assert_eq!(
        run_with_host_schema(
            "data((validate lax { <x xmlns:t='urn:t' \
             xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' \
             xsi:type='t:pair'><t:a>3</t:a></x> })/*:a) + 1",
            true
        ),
        "4"
    );
    // Names in the query still need `import schema`.
    assert_eq!(
        run_with_host_schema(&format!("validate type Q{{urn:t}}pair {{ {head} }}"), true),
        "XQST0104"
    );
}

#[test]
fn xpath_evaluate_sees_the_schema_when_asked() {
    // With `schema-aware` the expression has the schema types of the
    // calling query; without it they are unknown.
    let call = |options: &str| {
        run(&format!(
            "Q{{urn:urdr:xpath}}evaluate('t:small(7) instance of t:small', map {{ 'namespaces': map {{ 't': 'urn:t' }}{options} }})"
        ))
    };
    assert_eq!(call(", 'schema-aware': true()"), "true");
    assert_eq!(call(""), "XPST0051");
}
