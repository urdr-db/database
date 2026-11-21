//! In-memory tree properties (P1-01): document order, parent and sibling
//! links and string values agree with a reference walk.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use proptest::prelude::*;
use urdr_xdm::{NodeHandle, NodeKind};
use urdr_xml_parse::{ParseOptions, parse_tree};

fn xml_strategy() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![
        "[a-c &amp;]{1,4}".prop_map(|t| t.replace('&', "&amp;")),
        Just("<!--c-->".to_owned()),
        Just("<?p d?>".to_owned()),
        Just("<![CDATA[<x>]]>".to_owned()),
        Just("<e/>".to_owned()),
    ];
    leaf.prop_recursive(5, 60, 4, |inner| {
        (prop::collection::vec(inner, 0..4), any::<bool>()).prop_map(|(kids, attr)| {
            let a = if attr {
                " a='v' xmlns:s='u' s:b='w'"
            } else {
                ""
            };
            format!("<p:e xmlns:p='q'{a}>{}</p:e>", kids.join(""))
        })
    })
}

/// Pre-order walk: node, attributes, children.
fn walk(n: &NodeHandle, out: &mut Vec<NodeHandle>) {
    out.push(n.clone());
    for a in n.attributes() {
        assert_eq!(a.parent().as_ref(), Some(n));
        assert_eq!(a.kind(), NodeKind::Attribute);
        out.push(a);
    }
    let mut previous: Option<NodeHandle> = None;
    for c in n.children() {
        assert_eq!(c.parent().as_ref(), Some(n));
        if let Some(p) = &previous {
            // No two adjacent text nodes.
            assert!(!(p.kind() == NodeKind::Text && c.kind() == NodeKind::Text));
        }
        walk(&c, out);
        previous = Some(c);
    }
}

fn reference_string(n: &NodeHandle) -> String {
    match n.kind() {
        NodeKind::Document | NodeKind::Element => n
            .children()
            .map(|c| match c.kind() {
                NodeKind::Text | NodeKind::Element => reference_string(&c),
                _ => String::new(),
            })
            .collect(),
        _ => n.string_value(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn order_links_and_string_values(xml in xml_strategy()) {
        let tree = parse_tree(format!("<!--a--><r>{xml}</r><?z?>").as_bytes(), ParseOptions::default()).unwrap();
        let mut nodes = Vec::new();
        walk(&tree.root_handle(), &mut nodes);
        prop_assert_eq!(nodes.len(), tree.len());
        for pair in nodes.windows(2) {
            prop_assert!(pair[0] < pair[1]);
        }
        for n in &nodes {
            prop_assert_eq!(n.string_value(), reference_string(n));
        }
    }
}

#[test]
fn fixtures_load() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/fixtures");
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "xml") {
            let tree = parse_tree(&std::fs::read(&path).unwrap(), ParseOptions::default()).unwrap();
            assert!(tree.len() > 100, "{}", path.display());
        }
    }
}

/// A parsed tree is not validated, so it gives the untyped annotations of
/// the data model (SA-04).
#[test]
fn parsed_trees_are_untyped() {
    use urdr_xdm::{AtomicType, TypeAnnotation};
    let xml = b"<a xml:id='x' b='1'><!--c--><?p d?>t<e/></a>";
    let tree = parse_tree(xml, ParseOptions::default()).unwrap();
    let doc = tree.root_handle();
    assert_eq!(doc.type_annotation(), None);
    assert_eq!(doc.nilled(), None);
    let a = doc.children().next().unwrap();
    assert_eq!(a.type_annotation(), Some(TypeAnnotation::Untyped));
    assert_eq!(a.nilled(), Some(false));
    assert_eq!(
        a.typed_value(),
        Some(vec![urdr_xdm::AtomicValue::untyped("t")])
    );
    let attrs: Vec<NodeHandle> = a.attributes().collect();
    let untyped_atomic = Some(TypeAnnotation::Atomic(AtomicType::UntypedAtomic));
    for attr in &attrs {
        assert_eq!(attr.type_annotation(), untyped_atomic);
        assert!(!attr.is_idrefs());
    }
    let id = attrs
        .iter()
        .find(|n| n.name().unwrap().local_name() == "id")
        .unwrap();
    let b = attrs
        .iter()
        .find(|n| n.name().unwrap().local_name() == "b")
        .unwrap();
    assert!(id.is_id());
    assert!(!b.is_id());
    let kids: Vec<NodeHandle> = a.children().collect();
    assert_eq!(kids[0].kind(), NodeKind::Comment);
    assert_eq!(
        kids[0].typed_value(),
        Some(vec![urdr_xdm::AtomicValue::string("c")])
    );
    assert_eq!(kids[0].type_annotation(), None);
    assert_eq!(
        kids[1].typed_value(),
        Some(vec![urdr_xdm::AtomicValue::string("d")])
    );
    assert_eq!(kids[2].type_annotation(), untyped_atomic);
    assert!(!kids[3].is_id());
}
