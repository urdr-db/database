//! The `descendant` axes on a tree that finds its nodes itself
//! (`TreeSource::scans`, the in-memory tree) select what they select on a
//! tree that is walked link by link, in the same order.

use std::cmp::Ordering;
use std::sync::Arc;

use urdr_xdm::{Item, NodeHandle, NodeKey, NodeKind, QName, TreeId, TreeSource};
use urdr_xml_parse::{ParseOptions, Tree, parse_tree};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, Interrupt, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

/// The in-memory tree without its scan: every answer is the tree's, and
/// `scans` and `next_below` are the defaults of [`TreeSource`].
#[derive(Debug)]
struct Walked(Arc<Tree>);

impl TreeSource for Walked {
    fn tree_id(&self) -> TreeId {
        self.0.tree_id()
    }
    fn root(&self) -> NodeKey {
        self.0.root()
    }
    fn kind(&self, n: NodeKey) -> NodeKind {
        self.0.kind(n)
    }
    fn name(&self, n: NodeKey) -> Option<QName> {
        self.0.name(n)
    }
    fn parent(&self, n: NodeKey) -> Option<NodeKey> {
        self.0.parent(n)
    }
    fn first_child(&self, n: NodeKey) -> Option<NodeKey> {
        self.0.first_child(n)
    }
    fn next_sibling(&self, n: NodeKey) -> Option<NodeKey> {
        self.0.next_sibling(n)
    }
    fn first_attribute(&self, n: NodeKey) -> Option<NodeKey> {
        self.0.first_attribute(n)
    }
    fn next_attribute(&self, n: NodeKey) -> Option<NodeKey> {
        self.0.next_attribute(n)
    }
    fn in_scope_namespaces(&self, n: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        self.0.in_scope_namespaces(n)
    }
    fn string_value(&self, n: NodeKey) -> String {
        self.0.string_value(n)
    }
    fn base_uri(&self, n: NodeKey) -> Option<Arc<str>> {
        self.0.base_uri(n)
    }
    fn document_uri(&self, n: NodeKey) -> Option<Arc<str>> {
        self.0.document_uri(n)
    }
    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        self.0.compare(a, b)
    }
}

/// A document of some 9,000 nodes of every kind, with names that differ
/// by namespace, by prefix and by local name, and two elements `rare`
/// that are thousands of nodes apart.
fn document() -> Arc<Tree> {
    let mut xml = String::from("<?top x?><r xmlns:p='u' xmlns:q='u' x='0'><rare/>");
    for i in 0..600 {
        xml.push_str(&format!(
            "<b y='{i}'>t{i}<p:b/><!--c{i}--><b>u<q:b z='3'><c/></q:b></b></b>\
             <c><b/><?b d{i}?><?e f?></c><p:c>v</p:c>"
        ));
    }
    xml.push_str("<rare><b/></rare></r><!--end-->");
    parse_tree(xml.as_bytes(), ParseOptions::default()).unwrap()
}

/// What `query` (XPath, for its namespace axis) gives from the root of
/// `source`: the key of each node,
/// or the string of each other item.
fn answer(query: &str, source: &Arc<dyn TreeSource>) -> Vec<String> {
    let context = StaticContext::new(Language::XPath, Version::V3_1);
    let plan = lower(&analyze_query(query, &context, &NoModules).unwrap()).unwrap();
    let ctx = DynamicContext {
        context_item: Some(Item::Node(NodeHandle::new(Arc::clone(source), NodeKey(0)))),
        ..DynamicContext::default()
    };
    evaluate_to_sequence(&plan, &ctx)
        .unwrap()
        .iter()
        .map(|item| match item {
            Item::Node(n) if n.namespace_owner().is_some() => {
                format!("namespace {}", n.string_value())
            }
            Item::Node(n) => format!("{:?}", n.key()),
            Item::Atomic(a) => format!("{a:?}"),
            _ => String::from("?"),
        })
        .collect()
}

#[test]
fn a_scan_selects_what_a_walk_selects() {
    let tree = document();
    assert!(tree.scans());
    let scanned: Arc<dyn TreeSource> = tree.clone();
    let walked: Arc<dyn TreeSource> = Arc::new(Walked(tree));
    assert!(!walked.scans());
    let queries = [
        // Every test a scan answers, from the document node.
        ("//*", 4804),
        ("//b", 1801),
        ("//rare", 2),
        ("//nothing", 0),
        ("//Q{u}b", 1200),
        ("//*:b", 3001),
        ("//*:c", 1800),
        ("//Q{u}*", 1800),
        ("//Q{}*", 3004),
        ("//text()", 1800),
        ("//comment()", 601),
        ("//processing-instruction()", 1201),
        ("//processing-instruction(b)", 600),
        ("//processing-instruction(top)", 1),
        ("//node()", 8406),
        ("//element()", 4804),
        ("//element(b)", 1801),
        ("/descendant::b", 1801),
        ("/descendant-or-self::node()", 8407),
        ("/descendant-or-self::rare", 2),
        // From an element, with and without itself.
        ("/r/descendant::b", 1801),
        ("/r/descendant-or-self::r", 1),
        ("/r/descendant::r", 0),
        ("/r/b/descendant-or-self::b", 1200),
        ("/r/b/descendant::b", 600),
        ("/r/b/descendant-or-self::*", 3000),
        ("/r/b/descendant::node()", 4200),
        ("/r/rare/descendant-or-self::node()", 3),
        ("/r/c/descendant::processing-instruction(e)", 600),
        // Nothing is below an attribute, a text, a comment or a namespace
        // node, and `descendant-or-self` still gives the node itself.
        ("/r/b/@y/descendant::node()", 0),
        ("/r/b/@y/descendant-or-self::node()", 600),
        ("/r/b/@y/descendant-or-self::*", 0),
        ("/r/b/text()/descendant-or-self::text()", 600),
        ("/r/b/text()/descendant::node()", 0),
        ("/r/b/comment()/descendant-or-self::comment()", 600),
        ("/r/rare/namespace::*/descendant-or-self::node()", 6),
        ("/r/rare/namespace::*/descendant::node()", 0),
        // Tests a scan does not answer are walked on both.
        ("//attribute()", 1201),
        ("//@y", 600),
        ("/descendant-or-self::document-node()", 1),
        ("//document-node()", 0),
        // Predicates count among the nodes of one step, in order.
        ("//b[2]", 1),
        ("(//b)[2]", 1),
        ("(//b)[last()]", 1),
        ("/descendant::b[position() = (1, 1801)]", 2),
        ("/descendant::rare[2]", 1),
        ("//b[@y = '599']", 1),
        ("//c[.//b]", 600),
        ("//c[not(.//rare)]", 1200),
        ("//rare[.//b]", 1),
        ("//b[descendant::c]", 1200),
        ("//b[descendant-or-self::Q{u}b]", 1200),
        ("for $b in //b[@y] return ($b//c)[1]", 600),
        ("//c//text()", 0),
        ("//Q{u}c//text()", 600),
        ("//b//b//c", 600),
    ];
    for (query, count) in queries {
        let found = answer(query, &scanned);
        assert_eq!(found.len(), count, "{query}");
        assert_eq!(found, answer(query, &walked), "{query}");
    }
    for query in [
        "exists(//rare)",
        "exists(//nothing)",
        "empty(//rare/descendant::rare)",
        "count(//*)",
        "count(//b/descendant-or-self::node())",
        "boolean(/r/rare[2]/descendant::b)",
        "string-join(//rare/count(.//node()), ' ')",
        "//b[@y = '7']//text() ! string()",
    ] {
        assert_eq!(answer(query, &scanned), answer(query, &walked), "{query}");
    }
}

#[test]
fn a_step_that_finds_nothing_can_be_stopped() {
    // No node of the document passes the test, so the step never gets to
    // a node: it stops where the tree pauses.
    let tree: Arc<dyn TreeSource> = document();
    let context = StaticContext::new(Language::XPath, Version::V3_1);
    for query in ["//nothing", "exists(//nothing)", "//r[.//nothing]"] {
        let plan = lower(&analyze_query(query, &context, &NoModules).unwrap()).unwrap();
        let ctx = DynamicContext {
            context_item: Some(Item::Node(NodeHandle::new(Arc::clone(&tree), NodeKey(0)))),
            interrupt: Interrupt::new(),
            ..DynamicContext::default()
        };
        ctx.interrupt.stop(urdr_xq_exec::StopReason::Cancelled);
        let err = evaluate_to_sequence(&plan, &ctx).unwrap_err();
        assert_eq!(err.prefixed_code(), "urdr:CANC0001", "{query}");
    }
}
