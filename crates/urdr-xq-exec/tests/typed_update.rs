//! Updates of validated trees (`upd:removeType`, `upd:setToUntyped`): the
//! nodes an update leaves alone keep their types, the nodes it changes
//! and their ancestors lose them, and the copies of a copy clause are
//! untyped.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::{Arc, OnceLock};

use urdr_xdm::{Item, NodeHandle};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_validate::xsd::{self, Schema};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_program};
use urdr_xq_exec::{DynamicContext, evaluate_updating};
use urdr_xq_plan::{LowerOptions, lower_with};
use urdr_xq_syntax::{Language, Version};

const SCHEMA: &str = r#"
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:t" xmlns:t="urn:t" elementFormDefault="qualified">
  <xs:element name="list">
    <xs:complexType>
      <xs:sequence><xs:element ref="t:item" maxOccurs="unbounded"/></xs:sequence>
    </xs:complexType>
  </xs:element>
  <xs:element name="item">
    <xs:complexType>
      <xs:simpleContent>
        <xs:extension base="xs:integer">
          <xs:attribute name="n" type="xs:integer"/>
        </xs:extension>
      </xs:simpleContent>
    </xs:complexType>
  </xs:element>
</xs:schema>"#;

const DOC: &str = r#"<list xmlns="urn:t"><item n="1">10</item><item n="2">20</item></list>"#;

/// The schema, loaded once: anonymous types are told apart by identity,
/// so the queries and the document must share one.
fn schema() -> Arc<Schema> {
    static SCHEMA_ONCE: OnceLock<Arc<Schema>> = OnceLock::new();
    Arc::clone(SCHEMA_ONCE.get_or_init(|| {
        let doc = parse_tree(SCHEMA.as_bytes(), ParseOptions::default())
            .unwrap()
            .root_handle();
        Arc::new(xsd::load(&[doc]).unwrap())
    }))
}

/// Runs `q` with the schema in scope and `doc` as context item: its
/// result as text, and the context item after its updates are applied.
fn run(q: &str, doc: &NodeHandle) -> (String, NodeHandle) {
    let schema = schema();
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.update = true;
    ctx.schema = Some(Arc::clone(&schema));
    ctx.namespaces.push(("t".into(), "urn:t".into()));
    let program = analyze_program(q, &ctx, &NoModules).unwrap();
    let namespaces = [("t".to_owned(), "urn:t".to_owned())];
    let plan = lower_with(
        &program.main,
        &LowerOptions {
            namespaces: &namespaces,
            schemas: &program.schemas,
            ..LowerOptions::default()
        },
    )
    .unwrap();
    let dc = DynamicContext {
        context_item: Some(Item::Node(doc.clone())),
        ..DynamicContext::default()
    };
    let (seq, pul) = evaluate_updating(&plan, &dc).unwrap();
    let applied = urdr_xq_update::apply(&pul).unwrap();
    let after = applied.new_root(doc).unwrap_or(doc).clone();
    let text = seq
        .iter()
        .map(|i| match i {
            Item::Atomic(a) => urdr_xsd_types::to_string(a),
            _ => "?".into(),
        })
        .collect::<Vec<_>>()
        .join(" ");
    (text, after)
}

fn validated() -> NodeHandle {
    let doc = parse_tree(DOC.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle();
    xsd::validate(&schema(), &doc).unwrap()
}

const TYPES: &str = "(/t:list instance of schema-element(t:list), \
     /t:list/t:item[1] instance of schema-element(t:item), \
     /t:list/t:item[1]/@n instance of attribute(*, xs:integer), \
     /t:list/t:item[2] instance of schema-element(t:item))";

#[test]
fn an_update_removes_the_types_of_what_it_changes_and_their_ancestors() {
    let doc = validated();
    assert_eq!(run(TYPES, &doc).0, "true true true true");
    let (_, after) = run("replace value of node /t:list/t:item[1] with 11", &doc);
    assert_eq!(run(TYPES, &after).0, "false false true true");
    assert_eq!(
        run(
            "/t:list instance of element(*, xs:anyType), data(/t:list/t:item[2]) + 1",
            &after
        )
        .0,
        "true 21"
    );
    let (_, after) = run("replace value of node /t:list/t:item[1]/@n with 3", &doc);
    assert_eq!(run(TYPES, &after).0, "false false false true");
}

#[test]
fn comments_and_processing_instructions_leave_types_alone() {
    let doc = validated();
    let (_, after) = run("insert node <!--c--> as first into /t:list/t:item[1]", &doc);
    assert_eq!(run(TYPES, &after).0, "true true true true");
}

#[test]
fn inserted_copies_keep_their_types_under_typed_parents() {
    let doc = validated();
    let (_, after) = run(
        "declare construction preserve; \
         insert node /t:list/t:item[2] as last into /t:list",
        &doc,
    );
    assert_eq!(
        run(
            "/t:list instance of schema-element(t:list), \
             /t:list/t:item[3] instance of schema-element(t:item), \
             /t:list/t:item[1] instance of schema-element(t:item)",
            &after
        )
        .0,
        "false true true"
    );
    let (_, after) = run(
        "declare construction strip; \
         insert node /t:list/t:item[2] as last into /t:list",
        &doc,
    );
    assert_eq!(
        run(
            "/t:list/t:item[3] instance of element(*, xs:untyped)",
            &after
        )
        .0,
        "true"
    );
}

#[test]
fn copies_of_a_copy_clause_are_untyped() {
    let doc = validated();
    assert_eq!(
        run(
            "declare construction preserve; \
             copy $c := /t:list modify () \
             return ($c instance of element(*, xs:untyped), \
                     $c/t:item[1]/@n instance of attribute(*, xs:untypedAtomic))",
            &doc
        )
        .0,
        "true true"
    );
}

#[test]
fn a_renamed_processing_instruction_takes_no_default_namespace() {
    let doc = validated();
    assert_eq!(
        run(
            "declare default element namespace 'urn:x'; \
             copy $c := document { processing-instruction a { 'b' } } \
             modify rename node $c/processing-instruction() as 'z' \
             return name($c/processing-instruction())",
            &doc
        )
        .0,
        "z"
    );
}

/// The error code an updating query raises, its updates applied.
fn error(q: &str, doc: &NodeHandle) -> String {
    let schema = schema();
    let mut ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    ctx.update = true;
    ctx.schema = Some(Arc::clone(&schema));
    ctx.namespaces.push(("t".into(), "urn:t".into()));
    let program = analyze_program(q, &ctx, &NoModules).unwrap();
    let namespaces = [("t".to_owned(), "urn:t".to_owned())];
    let plan = lower_with(
        &program.main,
        &LowerOptions {
            namespaces: &namespaces,
            schemas: &program.schemas,
            ..LowerOptions::default()
        },
    )
    .unwrap();
    let dc = DynamicContext {
        context_item: Some(Item::Node(doc.clone())),
        ..DynamicContext::default()
    };
    match evaluate_updating(&plan, &dc) {
        Err(e) => e.prefixed_code(),
        Ok((_, pul)) => match urdr_xq_update::apply(&pul) {
            Err(e) => format!("err:{}", e.code),
            Ok(_) => "no error".into(),
        },
    }
}

#[test]
fn revalidation_types_the_changed_tree_afresh() {
    let doc = validated();
    let (_, after) = run(
        "declare revalidation strict; \
         replace value of node /t:list/t:item[1] with 11",
        &doc,
    );
    assert_eq!(run(TYPES, &after).0, "true true true true");
    assert_eq!(run("data(/t:list/t:item[1]) + 1", &after).0, "12");
    let (_, after) = run(
        "declare revalidation lax; \
         insert node <t:item n='3'>30</t:item> as last into /t:list",
        &doc,
    );
    assert_eq!(
        run(
            "/t:list/t:item[3] instance of schema-element(t:item), data(/t:list/t:item[3]/@n) * 2",
            &after
        )
        .0,
        "true 6"
    );
}

#[test]
fn revalidation_rejects_an_invalid_tree() {
    let doc = validated();
    assert_eq!(
        error(
            "declare revalidation strict; \
             replace value of node /t:list/t:item[1] with 'ten'",
            &doc
        ),
        "err:XQDY0027"
    );
    assert_eq!(
        error(
            "declare revalidation skip; \
             replace value of node /t:list/t:item[1] with 'ten'",
            &doc
        ),
        "no error"
    );
    // A copy is revalidated too, and an element no schema declares fails
    // strict revalidation.
    assert_eq!(
        error(
            "declare revalidation strict; \
             copy $c := <other/> modify insert node <x/> into $c return $c",
            &doc
        ),
        "err:XQDY0084"
    );
}
