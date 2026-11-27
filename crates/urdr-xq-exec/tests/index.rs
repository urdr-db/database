//! The path index hook: plans rewritten to use index scans give the same
//! results as the original plans (P1-02 rewrite check), with index results
//! from a reference index built by walking the document.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::prelude::*;
use urdr_xdm::{Item, NodeHandle, NodeKind};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, IndexResults, evaluate_to_sequence};
use urdr_xq_plan::{IndexPath, IndexStep, Op, index_scans, lower, use_path_index};
use urdr_xq_syntax::{Language, Version};

fn plan(q: &str) -> Op {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap()
}

/// Every element and attribute of the tree, in document order.
fn indexed_nodes(n: &NodeHandle, out: &mut Vec<NodeHandle>) {
    if n.kind() == NodeKind::Element {
        out.push(n.clone());
        out.extend(n.attributes());
    }
    for c in n.children() {
        indexed_nodes(&c, out);
    }
}

/// The node's path from the document node: element and attribute steps.
fn path_of(n: &NodeHandle) -> Vec<NodeHandle> {
    let mut v = vec![n.clone()];
    let mut p = n.parent();
    while let Some(x) = p {
        if x.kind() == NodeKind::Document {
            break;
        }
        p = x.parent();
        v.push(x);
    }
    v.reverse();
    v
}

fn step_matches(s: &IndexStep, n: &NodeHandle) -> bool {
    let name = n.name().unwrap();
    n.kind() == s.kind
        && s.local.as_deref().is_none_or(|l| l == name.local_name())
        && s.namespace
            .as_deref()
            .is_none_or(|u| u == name.namespace().unwrap_or(""))
}

fn path_matches(steps: &[IndexStep], path: &[NodeHandle]) -> bool {
    match (steps.split_first(), path.split_first()) {
        (None, None) => true,
        (Some((s, rs)), Some((n, rn))) => {
            (step_matches(s, n) && path_matches(rs, rn))
                || (s.descendant && n.kind() == NodeKind::Element && path_matches(steps, rn))
        }
        _ => false,
    }
}

/// A reference index: walks the document for every scan.
#[derive(Debug)]
struct Reference {
    scans: Vec<(usize, IndexPath)>,
    calls: AtomicUsize,
}

impl IndexResults for Reference {
    fn scan(
        &self,
        id: usize,
        root: &NodeHandle,
    ) -> Option<Box<dyn Iterator<Item = NodeHandle> + '_>> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let (_, path) = self.scans.iter().find(|(i, _)| *i == id)?;
        let mut all = Vec::new();
        indexed_nodes(root, &mut all);
        let found: Vec<_> = all
            .into_iter()
            .filter(|n| path_matches(&path.steps, &path_of(n)))
            .collect();
        Some(Box::new(found.into_iter()))
    }
}

fn names(seq: &urdr_xdm::Sequence) -> Vec<Item> {
    seq.iter().cloned().collect()
}

const QUERIES: &[&str] = &[
    "//e",
    "//f/@x",
    "/r/e/e",
    "/r//e/@a",
    "//e[@a = 'v']",
    "//e[@a = 'v' and f]/f/@x",
    "//e//f",
    "/r/*/@*",
    "//e[1]",
    "/r/e[2]/f",
    "//f/ancestor::e/@b",
    "(//e, //f)",
    "//e[/r/e/@a = 'v']",
    "/r/e/text()",
];

fn xml_strategy() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![
        "[a-c]{1,3}".prop_map(|t| t),
        Just("<!--c-->".to_owned()),
        Just("<f/>".to_owned()),
        Just("<f x='1'/>".to_owned()),
        Just("<p:f xmlns:p='u' x='2'/>".to_owned()),
    ];
    leaf.prop_recursive(5, 60, 4, |inner| {
        (prop::collection::vec(inner, 0..4), any::<bool>()).prop_map(|(kids, attr)| {
            let a = if attr { " a='v' b='w'" } else { "" };
            format!("<e{a}>{}</e>", kids.join(""))
        })
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn index_plans_match_plain_plans(xml in xml_strategy()) {
        let tree = parse_tree(format!("<r>{xml}</r>").as_bytes(), ParseOptions::default()).unwrap();
        let root = Item::Node(tree.root_handle());
        for q in QUERIES {
            let plain = plan(q);
            let rewritten = use_path_index(plain.clone());
            let reference = Arc::new(Reference {
                scans: index_scans(&rewritten).into_iter().map(|s| (s.id, s.path.clone())).collect(),
                calls: AtomicUsize::new(0),
            });
            let without = DynamicContext { context_item: Some(root.clone()), ..DynamicContext::default() };
            let with = DynamicContext {
                context_item: Some(root.clone()),
                index: Some(reference.clone()),
                ..DynamicContext::default()
            };
            let want = evaluate_to_sequence(&plain, &without).unwrap();
            let got = evaluate_to_sequence(&rewritten, &with).unwrap();
            prop_assert_eq!(names(&got), names(&want), "query {}", q);
            // The fallback alone gives the same result too.
            let fallback = evaluate_to_sequence(&rewritten, &without).unwrap();
            prop_assert_eq!(names(&fallback), names(&want), "fallback of {}", q);
            if !reference.scans.is_empty() {
                prop_assert!(reference.calls.load(Ordering::Relaxed) > 0, "index unused for {}", q);
            }
        }
    }
}

#[test]
fn scans_of_another_document_fall_back() {
    let a = parse_tree(b"<r><e/></r>", ParseOptions::default()).unwrap();
    let b = parse_tree(b"<r><e/><e/></r>", ParseOptions::default()).unwrap();
    let rewritten = use_path_index(plan("//e"));
    /// Answers only for document `a`.
    #[derive(Debug)]
    struct OnlyA(urdr_xdm::TreeId, Vec<urdr_xdm::SentNode>);
    impl IndexResults for OnlyA {
        fn scan(
            &self,
            _: usize,
            root: &NodeHandle,
        ) -> Option<Box<dyn Iterator<Item = NodeHandle> + '_>> {
            (root.tree().tree_id() == self.0).then(|| {
                let nodes = self.1.iter().map(urdr_xdm::SentNode::to_local);
                Box::new(nodes) as Box<dyn Iterator<Item = NodeHandle>>
            })
        }
    }
    let a_root = a.root_handle();
    let e = a_root.children().next().unwrap().children().next().unwrap();
    let ctx = DynamicContext {
        context_item: Some(Item::Node(b.root_handle())),
        index: Some(Arc::new(OnlyA(a_root.tree().tree_id(), vec![e.to_sent()]))),
        ..DynamicContext::default()
    };
    assert_eq!(evaluate_to_sequence(&rewritten, &ctx).unwrap().len(), 2);
}
