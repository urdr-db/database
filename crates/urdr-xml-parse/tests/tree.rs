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
