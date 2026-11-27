//! Evaluator tests (P1-03): the slice 1 query, axes against a reference
//! walk, comparisons, predicates and laziness.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cmp::Ordering;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

use proptest::prelude::*;
use urdr_xdm::{Item, NodeHandle, NodeKey, NodeKind, QName, Sequence, TreeId, TreeSource};
use urdr_xml_parse::{ParseOptions, Tree, parse_tree};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, DynamicError, evaluate, evaluate_to_sequence};
use urdr_xq_plan::{Op, lower};
use urdr_xq_syntax::{Language, Version};

fn plan(q: &str) -> Op {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap()
}

fn run(q: &str, context: Option<Item>) -> Result<Sequence, DynamicError> {
    let ctx = DynamicContext {
        context_item: context,
        ..DynamicContext::default()
    };
    evaluate_to_sequence(&plan(q), &ctx)
}

fn doc(xml: &str) -> NodeHandle {
    parse_tree(xml.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle()
}

/// Each item serialized on its own with the JSON method, as the protocol
/// sends results (attributes as their values), then joined into a JSON
/// array as the client shows them.
fn json_items(seq: &Sequence) -> String {
    let params = Params {
        json_attribute_values: true,
        ..Params::for_method(Method::Json)
    };
    let items: Vec<String> = seq
        .iter()
        .map(|i| serialize(&Sequence::one(i.clone()), &params).unwrap())
        .collect();
    format!("[{}]", items.join(","))
}

fn haller() -> NodeHandle {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/fixtures/haller1_0001-0017.xml");
    let bytes = std::fs::read(path).unwrap();
    parse_tree(&bytes, ParseOptions::default())
        .unwrap()
        .root_handle()
}

#[test]
fn slice_1_query() {
    let result = run(
        "//lemma[. = 'všemír']/ancestor::entry/@num",
        Some(Item::Node(haller())),
    )
    .unwrap();
    assert_eq!(json_items(&result), r#"["1"]"#);
}

#[test]
fn paths_and_predicates() {
    let d = doc("<r><a n='1'><b>x</b><b>y</b></a><a n='2'><b>y</b></a></r>");
    let ctx = Some(Item::Node(d));
    let names = |q: &str| {
        let s = run(q, ctx.clone()).unwrap();
        s.iter()
            .map(|i| i.as_node().unwrap().string_value())
            .collect::<Vec<_>>()
    };
    assert_eq!(names("//b[. = 'y']/../@n"), ["1", "2"]);
    assert_eq!(names("/r/a/b[2]"), ["y"]);
    assert_eq!(names("(//b)[2]"), ["y"]);
    assert_eq!(names("//b[1]"), ["x", "y"]);
    assert_eq!(names("//a[@n = 2]/b"), ["y"]);
    assert_eq!(names("//a[@n = (3, 1)]/@n"), ["1"]);
    assert_eq!(names("//b/ancestor::*[1]/@n"), ["1", "2"]);
    assert_eq!(names("//b[. = 'x' or @q]"), ["x"]);
    assert_eq!(names("//b[. != 'x' and . = 'y']"), ["y", "y"]);
    assert_eq!(names("//a[@n eq '2']/b"), ["y"]);
    assert!(names("//nothing").is_empty());
    // Duplicates from several inputs are removed and sorted.
    assert_eq!(names("//b/ancestor::r"), ["xyy"]);
}

#[test]
fn errors() {
    let code = |q: &str, ctx: Option<Item>| run(q, ctx).unwrap_err().prefixed_code();
    let d = Some(Item::Node(doc("<a><b/><b/></a>")));
    assert_eq!(code("//b", None), "err:XPDY0002");
    assert_eq!(code("(1, 2)/a", d.clone()), "err:XPTY0019");
    assert_eq!(code("//a[b eq 'x']", d.clone()), "err:XPTY0004");
    assert_eq!(code("//a[(1, 2) = 'x']", d.clone()), "err:XPTY0004");
    // A last step that mixes nodes and other items is XPTY0018, but on the
    // left of another `/` it is the non-nodes there that are the error.
    let mixed = "/a/b/(if (position() eq 1) then 1 else .)";
    assert_eq!(code(mixed, d.clone()), "err:XPTY0018");
    assert_eq!(code(&format!("{mixed}/c"), d.clone()), "err:XPTY0019");
    // `/` needs a document node at the root.
    let tree = parse_tree(b"<x y='1'/>", ParseOptions::default()).unwrap();
    let x = tree.root_handle().children().next().unwrap();
    assert_eq!(run("/x", Some(Item::Node(x))).unwrap().len(), 1);
    assert_eq!(
        code("/x", Some(Item::Atomic(urdr_xdm::AtomicValue::integer(1)))),
        "err:XPTY0020"
    );
}

#[test]
fn general_comparison_conversions() {
    let d = Some(Item::Node(doc("<a><n>10</n><n>9</n></a>")));
    let count = |q: &str| run(q, d.clone()).unwrap().len();
    // Untyped compared with a number is compared as a number...
    assert_eq!(count("//n[. > 9]"), 1);
    // ...and with a string as a string ('9' > '10').
    assert_eq!(count("//n[. > '9']"), 0);
    assert_eq!(count("//n[. = 10.0]"), 1);
    assert_eq!(count("//a[n = n]"), 1);
}

/// A tree that counts navigation calls, to show evaluation is lazy.
#[derive(Debug)]
struct Counting {
    inner: Arc<Tree>,
    calls: AtomicUsize,
}

impl Counting {
    fn tick(&self) {
        self.calls.fetch_add(1, AtomicOrdering::Relaxed);
    }
}

impl TreeSource for Counting {
    fn tree_id(&self) -> TreeId {
        self.inner.tree_id()
    }
    fn root(&self) -> NodeKey {
        self.inner.root()
    }
    fn kind(&self, n: NodeKey) -> NodeKind {
        self.inner.kind(n)
    }
    fn name(&self, n: NodeKey) -> Option<QName> {
        self.inner.name(n)
    }
    fn parent(&self, n: NodeKey) -> Option<NodeKey> {
        self.tick();
        self.inner.parent(n)
    }
    fn first_child(&self, n: NodeKey) -> Option<NodeKey> {
        self.tick();
        self.inner.first_child(n)
    }
    fn next_sibling(&self, n: NodeKey) -> Option<NodeKey> {
        self.tick();
        self.inner.next_sibling(n)
    }
    fn first_attribute(&self, n: NodeKey) -> Option<NodeKey> {
        self.inner.first_attribute(n)
    }
    fn next_attribute(&self, n: NodeKey) -> Option<NodeKey> {
        self.inner.next_attribute(n)
    }
    fn in_scope_namespaces(&self, n: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        self.inner.in_scope_namespaces(n)
    }
    fn string_value(&self, n: NodeKey) -> String {
        self.inner.string_value(n)
    }
    fn base_uri(&self, n: NodeKey) -> Option<Arc<str>> {
        self.inner.base_uri(n)
    }
    fn document_uri(&self, n: NodeKey) -> Option<Arc<str>> {
        self.inner.document_uri(n)
    }
    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        self.inner.compare(a, b)
    }
}

#[test]
fn evaluation_is_lazy() {
    let mut xml = String::from("<r>");
    for i in 0..10_000 {
        xml.push_str(&format!("<e><v>{i}</v></e>"));
    }
    xml.push_str("</r>");
    let inner = parse_tree(xml.as_bytes(), ParseOptions::default()).unwrap();
    let counting = Arc::new(Counting {
        inner,
        calls: AtomicUsize::new(0),
    });
    let source: Arc<dyn TreeSource> = counting.clone();
    let root = NodeHandle::new(source, NodeKey(0));
    let ctx = DynamicContext {
        context_item: Some(Item::Node(root)),
        ..DynamicContext::default()
    };
    let p = plan("//e[v = '3']");
    let first = evaluate(&p, &ctx).next().unwrap().unwrap();
    assert_eq!(first.as_node().unwrap().string_value(), "3");
    let calls = counting.calls.load(AtomicOrdering::Relaxed);
    assert!(
        calls < 100,
        "pulling the first result made {calls} navigation calls"
    );
    // A positional predicate stops its input.
    counting.calls.store(0, AtomicOrdering::Relaxed);
    let p = plan("(//v)[2]");
    assert_eq!(evaluate_to_sequence(&p, &ctx).unwrap().len(), 1);
    let calls = counting.calls.load(AtomicOrdering::Relaxed);
    assert!(calls < 100, "(//v)[2] made {calls} navigation calls");
    // So does `[position() le N]`, after the N-th item, also when a
    // filter before it drops most items.
    for q in [
        "(//v)[position() le 3]",
        "(//v)[position() lt 4]",
        "(//e[v = ('1', '2', '3')])[position() le 3]",
    ] {
        counting.calls.store(0, AtomicOrdering::Relaxed);
        assert_eq!(
            evaluate_to_sequence(&plan(q), &ctx).unwrap().len(),
            3,
            "{q}"
        );
        let calls = counting.calls.load(AtomicOrdering::Relaxed);
        assert!(calls < 100, "{q} made {calls} navigation calls");
    }
}

#[test]
fn position_limits_keep_the_first_items_and_their_errors() {
    let joined = |q: &str| -> String {
        let seq = run(&format!("string-join(({q}) ! string(.), ' ')"), None).unwrap();
        seq.iter()
            .next()
            .unwrap()
            .as_atomic()
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(joined("(1 to 10)[position() le 3]"), "1 2 3");
    assert_eq!(joined("(1 to 10)[position() lt 3]"), "1 2");
    assert_eq!(joined("(1 to 10)[position() <= 0]"), "");
    assert_eq!(joined("(1 to 2)[position() le 5]"), "1 2");
    // Items after the last kept one are not evaluated...
    assert_eq!(joined("(1, 2, error())[position() le 2]"), "1 2");
    // ...but an error before it still is one.
    assert!(run("(1, error(), 3)[position() le 2]", None).is_err());
}

// ---- axes against a reference walk ----

fn xml_strategy() -> impl Strategy<Value = String> {
    let leaf = prop_oneof![
        "[a-c]{1,3}".prop_map(|t| t),
        Just("<!--c-->".to_owned()),
        Just("<?p d?>".to_owned()),
        Just("<e/>".to_owned()),
        Just("<f x='1'/>".to_owned()),
    ];
    leaf.prop_recursive(5, 60, 4, |inner| {
        (prop::collection::vec(inner, 0..4), any::<bool>()).prop_map(|(kids, attr)| {
            let a = if attr { " a='v' b='w'" } else { "" };
            format!("<e{a}>{}</e>", kids.join(""))
        })
    })
}

/// Every node of the tree in document order, attributes after their element.
fn all_nodes(root: &NodeHandle) -> Vec<NodeHandle> {
    let mut out = vec![root.clone()];
    out.extend(root.attributes());
    for c in root.children() {
        out.extend(all_nodes(&c));
    }
    out
}

fn ancestors(n: &NodeHandle) -> Vec<NodeHandle> {
    let mut v = Vec::new();
    let mut p = n.parent();
    while let Some(x) = p {
        p = x.parent();
        v.push(x);
    }
    v
}

fn is_attr(n: &NodeHandle) -> bool {
    n.kind() == NodeKind::Attribute
}

fn reference(axis: &str, n: &NodeHandle, all: &[NodeHandle]) -> Vec<NodeHandle> {
    let anc = ancestors(n);
    let keep: Box<dyn Fn(&NodeHandle) -> bool> = match axis {
        "child" => Box::new(|m| !is_attr(m) && m.parent().as_ref() == Some(n)),
        "attribute" => Box::new(|m| is_attr(m) && m.parent().as_ref() == Some(n)),
        "self" => Box::new(|m| m == n),
        "parent" => Box::new(|m| n.parent().as_ref() == Some(m)),
        "ancestor" => Box::new(|m| anc.contains(m)),
        "ancestor-or-self" => Box::new(|m| m == n || anc.contains(m)),
        "descendant" => Box::new(|m| !is_attr(m) && ancestors(m).contains(n)),
        "descendant-or-self" => Box::new(|m| m == n || (!is_attr(m) && ancestors(m).contains(n))),
        "following" => Box::new(|m| !is_attr(m) && m > n && !ancestors(m).contains(n)),
        "preceding" => Box::new(|m| !is_attr(m) && m < n && !anc.contains(m)),
        "following-sibling" => Box::new(|m| {
            !is_attr(n) && !is_attr(m) && m > n && m.parent().is_some() && m.parent() == n.parent()
        }),
        "preceding-sibling" => Box::new(|m| {
            !is_attr(n) && !is_attr(m) && m < n && m.parent().is_some() && m.parent() == n.parent()
        }),
        _ => unreachable!(),
    };
    all.iter().filter(|m| keep(m)).cloned().collect()
}

const AXES: [&str; 12] = [
    "child",
    "attribute",
    "self",
    "parent",
    "ancestor",
    "ancestor-or-self",
    "descendant",
    "descendant-or-self",
    "following",
    "preceding",
    "following-sibling",
    "preceding-sibling",
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn axes_match_reference(xml in xml_strategy()) {
        let root = doc(&format!("<r>{xml}</r>"));
        let all = all_nodes(&root);
        let plans: Vec<(&str, Op)> = AXES
            .iter()
            .map(|a| {
                let test = if *a == "attribute" { "attribute()" } else { "node()" };
                (*a, plan(&format!("{a}::{test}")))
            })
            .collect();
        for n in &all {
            let ctx = DynamicContext { context_item: Some(Item::Node(n.clone())), ..DynamicContext::default() };
            for (a, p) in &plans {
                let got: Vec<NodeHandle> = evaluate_to_sequence(p, &ctx)
                    .unwrap()
                    .iter()
                    .map(|i| i.as_node().unwrap().clone())
                    .collect();
                let want = reference(a, n, &all);
                prop_assert_eq!(got, want, "axis {} from {:?}", a, n);
            }
        }
    }

    #[test]
    fn reverse_axes_without_backward_links_match_reference(xml in xml_strategy()) {
        // `Counting` does not link backward, so `preceding` and
        // `preceding-sibling` read forwards and give the nodes backwards.
        let tree = Arc::new(Counting {
            inner: parse_tree(format!("<r>{xml}</r>").as_bytes(), ParseOptions::default()).unwrap(),
            calls: AtomicUsize::new(0),
        });
        prop_assert!(!tree.links_backward());
        let root = NodeHandle::new(tree, NodeKey(0));
        let all = all_nodes(&root);
        for a in ["preceding", "preceding-sibling"] {
            let p = plan(&format!("{a}::node()"));
            for n in &all {
                let ctx = DynamicContext { context_item: Some(Item::Node(n.clone())), ..DynamicContext::default() };
                let got: Vec<NodeHandle> = evaluate_to_sequence(&p, &ctx)
                    .unwrap()
                    .iter()
                    .map(|i| i.as_node().unwrap().clone())
                    .collect();
                prop_assert_eq!(got, reference(a, n, &all), "axis {} from {:?}", a, n);
            }
        }
    }

    #[test]
    fn reverse_axis_positions(xml in xml_strategy()) {
        let root = doc(&format!("<r>{xml}</r>"));
        let all = all_nodes(&root);
        let p = plan("ancestor-or-self::node()[1]");
        for n in &all {
            let ctx = DynamicContext { context_item: Some(Item::Node(n.clone())), ..DynamicContext::default() };
            let got = evaluate_to_sequence(&p, &ctx).unwrap();
            prop_assert_eq!(got.len(), 1);
            prop_assert_eq!(got.get(0).unwrap().as_node().unwrap(), n);
        }
    }
}

#[test]
fn positions_of_bound_sequences_local_and_global() {
    // `count`, `$v[n]`, `$v[last()]` and `subsequence` read a bound
    // sequence where it is, for global variables as for local ones.
    let q = "declare variable $g := (10, 20, 30, 40, 50); \
             declare variable $i := 2; declare variable $t := (1, 3); declare variable $z := (); \
             let $s := ('a', 'b', 'c') return string-join(( \
               count($g), $g[$i], $g[last()], $g[last() - $i], $s[last()], $s[last() - 1], \
               $g[$i + 10], '|', subsequence($g, 2, 2), '|', $g[$s[last()] = 'c'], '|', \
               $g[$t[last()]], $z[last()], count($z), (1 to 5)[. = $g[last()] div 10]) ! string(), ' ')";
    let got = run(q, None).unwrap();
    assert_eq!(
        got.get(0).unwrap().as_atomic().unwrap().as_str().unwrap(),
        "5 20 50 30 c b | 20 30 | 10 20 30 40 50 | 30 0 5"
    );
    let err = |q: &str| run(q, None).unwrap_err().code.to_string();
    let bad = "declare variable $e as xs:integer := 'x'; ";
    assert_eq!(err(&format!("{bad}count($e)")), "XPTY0004");
    assert_eq!(err(&format!("{bad}$e[1]")), "XPTY0004");
    assert_eq!(err(&format!("{bad}subsequence($e, 1)")), "XPTY0004");
}

#[test]
fn external_variables() {
    let q = "declare variable $w external; declare variable $n as xs:integer? external := (); \
             (//lemma[. = $w]/ancestor::entry/@num, $n)";
    let op = plan(q);
    let mut ctx = DynamicContext {
        context_item: Some(Item::Node(haller())),
        ..DynamicContext::default()
    };
    let name = |l: &str| urdr_xq_exec::VarName {
        namespace: "".into(),
        local: l.into(),
    };
    let err = evaluate_to_sequence(&op, &ctx).unwrap_err();
    assert_eq!(err.prefixed_code(), "err:XPDY0002");
    ctx.variables.insert(
        name("w"),
        Sequence::one(Item::Atomic(urdr_xdm::AtomicValue::string("všemír"))),
    );
    assert_eq!(
        json_items(&evaluate_to_sequence(&op, &ctx).unwrap()),
        r#"["1"]"#
    );
    ctx.variables.insert(
        name("n"),
        Sequence::one(Item::Atomic(urdr_xdm::AtomicValue::string("2"))),
    );
    let err = evaluate_to_sequence(&op, &ctx).unwrap_err();
    assert_eq!(err.prefixed_code(), "err:XPTY0004");
    ctx.variables.insert(
        name("n"),
        Sequence::one(Item::Atomic(urdr_xdm::AtomicValue::integer(2))),
    );
    assert_eq!(
        json_items(&evaluate_to_sequence(&op, &ctx).unwrap()),
        r#"["1",2]"#
    );
}

#[test]
fn interrupts_stop_evaluation() {
    use urdr_xq_exec::{Interrupt, StopReason};
    let op = plan("//*//*//*");
    for (reason, code) in [
        (StopReason::Cancelled, "urdr:CANC0001"),
        (StopReason::TimedOut, "urdr:TIME0001"),
    ] {
        let ctx = DynamicContext {
            context_item: Some(Item::Node(haller())),
            interrupt: Interrupt::new(),
            ..DynamicContext::default()
        };
        ctx.interrupt.stop(reason);
        // The first reason wins.
        ctx.interrupt.stop(StopReason::Cancelled);
        let err = evaluate_to_sequence(&op, &ctx).unwrap_err();
        assert_eq!(err.prefixed_code(), code);
    }
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let ctx = DynamicContext {
        context_item: Some(Item::Node(haller())),
        interrupt: Interrupt::with(None, Some(flag)),
        ..DynamicContext::default()
    };
    let err = evaluate_to_sequence(&op, &ctx).unwrap_err();
    assert_eq!(err.prefixed_code(), "urdr:CANC0001");
    let ctx = DynamicContext {
        context_item: Some(Item::Node(haller())),
        interrupt: Interrupt::with(Some(std::time::Instant::now()), None),
        ..DynamicContext::default()
    };
    let err = evaluate_to_sequence(&op, &ctx).unwrap_err();
    assert_eq!(err.prefixed_code(), "urdr:TIME0001");
}

/// The first check of an interrupt looks at the clock and at the flag of
/// its host, and then every 256th: a flag set after the first check is
/// seen by the 257th, not before and not later.
#[test]
fn an_interrupt_looks_at_its_host_at_the_first_check_and_every_256th() {
    use urdr_xq_exec::Interrupt;
    let span = urdr_xq_syntax::Span::default();
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let interrupt = Interrupt::with(None, Some(Arc::clone(&flag)));
    interrupt.check(span).unwrap();
    flag.store(true, AtomicOrdering::Relaxed);
    for n in 2..=256 {
        assert!(interrupt.check(span).is_ok(), "check {n}");
    }
    let err = interrupt.check(span).unwrap_err();
    assert_eq!(err.prefixed_code(), "urdr:CANC0001");
    // Once stopped it stays stopped, at every check.
    assert_eq!(
        interrupt.check(span).unwrap_err().prefixed_code(),
        "urdr:CANC0001"
    );
    // A copy counts with the interrupt it was copied from.
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let interrupt = Interrupt::with(None, Some(Arc::clone(&flag)));
    let copy = interrupt.clone();
    interrupt.check(span).unwrap();
    flag.store(true, AtomicOrdering::Relaxed);
    for n in 2..=256 {
        let which = if n % 2 == 0 { &copy } else { &interrupt };
        assert!(which.check(span).is_ok(), "check {n}");
    }
    assert!(copy.check(span).is_err());
    // A time limit that has passed stops the first check.
    let late = Interrupt::with(Some(std::time::Instant::now()), None);
    assert_eq!(
        late.check(span).unwrap_err().prefixed_code(),
        "urdr:TIME0001"
    );
}

/// Without a memory limit a reservation counts nothing and never fails,
/// whatever is asked of it and whether or not the query was stopped. With
/// a limit it counts, gives back what it held when it is dropped, and
/// fails once the query is stopped.
#[test]
fn a_reservation_counts_only_under_a_memory_limit() {
    use urdr_xq_exec::{Interrupt, StopReason};
    let span = urdr_xq_syntax::Span::default();
    let free = Interrupt::new();
    let mut a = free.reserve(usize::MAX / 2, span).unwrap();
    let mut b = free.reserve(usize::MAX / 2, span).unwrap();
    a.grow(usize::MAX / 4, span).unwrap();
    b.grow(usize::MAX / 4, span).unwrap();
    free.stop(StopReason::Cancelled);
    a.grow(1, span).unwrap();
    assert!(free.reserve(1, span).is_ok());
    drop((a, b));

    let limited = Interrupt::with_memory_limit(None, None, Some(100));
    let mut a = limited.reserve(60, span).unwrap();
    {
        let _b = limited.reserve(40, span).unwrap();
    }
    // What `_b` held is free again.
    a.grow(40, span).unwrap();
    drop(a);
    let mut c = limited.reserve(100, span).unwrap();
    assert_eq!(
        c.grow(1, span).unwrap_err().prefixed_code(),
        "urdr:LIMT0001"
    );
    // The query is stopped now, so nothing more can be reserved.
    drop(c);
    assert_eq!(
        limited.reserve(1, span).unwrap_err().prefixed_code(),
        "urdr:LIMT0001"
    );
}

#[test]
fn a_memory_limit_stops_a_query_that_holds_too_much() {
    use urdr_xq_exec::Interrupt;
    // A path that is not in document order on its own, so its result is
    // collected and sorted: every element of the fixture, held at once.
    let op = plan("//*/..");
    let limited = |bytes| DynamicContext {
        context_item: Some(Item::Node(haller())),
        interrupt: Interrupt::with_memory_limit(None, None, Some(bytes)),
        ..DynamicContext::default()
    };
    let err = evaluate_to_sequence(&op, &limited(10_000)).unwrap_err();
    assert_eq!(err.prefixed_code(), "urdr:LIMT0001");
    // Room for a few copies of all elements: enough for one run, not for
    // ten unless each run gives its memory back.
    let len = evaluate_to_sequence(&op, &limited(usize::MAX))
        .unwrap()
        .len();
    let elements = evaluate_to_sequence(&plan("//*"), &limited(usize::MAX))
        .unwrap()
        .len();
    let ctx = limited(4 * elements * std::mem::size_of::<Item>());
    for _ in 0..10 {
        assert_eq!(evaluate_to_sequence(&op, &ctx).unwrap().len(), len);
    }
}
