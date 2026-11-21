//! Queries answered with the path index (P1-02 with P1-14a) give the same
//! results as walking the same document in memory.
#![allow(clippy::unwrap_used)]

use urdr_engine::{CancelToken, DocumentRef, Engine, OutputMethod, QueryRequest, StoreMode};
use urdr_xdm::{Item, Sequence};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

const FIXTURES: &[(&str, &str)] = &[
    ("haller.xml", "haller1_0001-0017.xml"),
    ("sermo.xml", "Sermo_de_die_iudicii.xml"),
];

const QUERIES: &[&str] = &[
    "//lemma[. = 'všemír']/ancestor::entry/@num",
    "//entry/@num",
    "/TEI/text/body/entry/subEntry/@page",
    "//form//usg",
    "//subEntry[@page = '3']/num",
    "//*:p",
    "//Q{http://www.tei-c.org/ns/1.0}div/@type",
    "/*/@*",
    "//entry[@search = 'vesmir' and num]//lemma",
    "//lemma[1]",
];

fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../../testdata/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(path).unwrap()
}

/// The query walked over an in-memory tree, each item serialized as XML.
fn in_memory(xml: &[u8], q: &str) -> Vec<String> {
    let tree = urdr_xml_parse::parse_tree(xml, urdr_xml_parse::ParseOptions::default()).unwrap();
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap();
    let dynamic = DynamicContext {
        context_item: Some(Item::Node(tree.root_handle())),
        ..DynamicContext::default()
    };
    let params = Params {
        omit_xml_declaration: true,
        ..Params::for_method(Method::Xml)
    };
    let seq = evaluate_to_sequence(&plan, &dynamic).unwrap();
    seq.iter()
        .map(|i| match i {
            Item::Node(n) if n.kind() == urdr_xdm::NodeKind::Attribute => n.string_value(),
            i => serialize(&Sequence::one(i.clone()), &params).unwrap(),
        })
        .collect()
}

#[test]
fn indexed_queries_match_in_memory_walks() {
    let dir = tempfile::tempdir().unwrap();
    let session = Engine::open(dir.path(), admin_only())
        .unwrap()
        .session("admin");
    session.create_database("d").unwrap();
    session.create_collection("d", "c").unwrap();
    for (name, file) in FIXTURES {
        session
            .store_document("d", &format!("c/{name}"), StoreMode::Create, fixture(file))
            .unwrap();
    }
    for (name, file) in FIXTURES {
        for q in QUERIES {
            let request = QueryRequest {
                query: (*q).into(),
                output_method: Some(OutputMethod::Json),
                // Nodes as their XML in a JSON string, to compare with
                // the in-memory walk's XML.
                output_parameters: vec![("json-node-output-method".into(), "xml".into())],
                context: Some(DocumentRef {
                    database: "d".into(),
                    path: format!("c/{name}"),
                }),
                ..QueryRequest::default()
            };
            let got: Vec<String> = session
                .execute(&request, &CancelToken::new())
                .unwrap()
                .map(|i| {
                    let json: serde_json::Value = serde_json::from_slice(&i.unwrap().data).unwrap();
                    json.as_str().unwrap().to_owned()
                })
                .collect();
            let want = in_memory(&fixture(file), q);
            assert_eq!(got, want, "{q} on {name}");
        }
    }
}

fn admin_only() -> std::sync::Arc<urdr_engine::AccessControl> {
    let admin = urdr_engine::ScramCredential::new("admin password", 4096).unwrap();
    std::sync::Arc::new(urdr_engine::AccessControl::in_memory(admin))
}
