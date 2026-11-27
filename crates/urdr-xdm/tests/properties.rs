//! Property tests for sequence construction, equality and map keys.

use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use num_bigint::BigInt;
use proptest::prelude::*;
use urdr_xdm::{
    AtomicValue, Decimal, Integer, Item, MapKey, NodeHandle, NodeKey, NodeKind, QName, Sequence,
    SequenceBuilder, TreeId, TreeSource, XdmArray, XdmMap,
};

/// A flat tree: a document node (key 0) with `n` text children (keys 1..=n).
#[derive(Debug)]
struct FlatTree {
    id: TreeId,
    n: u64,
}

impl TreeSource for FlatTree {
    fn tree_id(&self) -> TreeId {
        self.id
    }
    fn root(&self) -> NodeKey {
        NodeKey(0)
    }
    fn kind(&self, node: NodeKey) -> NodeKind {
        if node.0 == 0 {
            NodeKind::Document
        } else {
            NodeKind::Text
        }
    }
    fn name(&self, _: NodeKey) -> Option<QName> {
        None
    }
    fn parent(&self, node: NodeKey) -> Option<NodeKey> {
        (node.0 != 0).then_some(NodeKey(0))
    }
    fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
        (node.0 == 0 && self.n > 0).then_some(NodeKey(1))
    }
    fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
        (node.0 != 0 && node.0 < self.n).then_some(NodeKey(node.0 + 1))
    }
    fn first_attribute(&self, _: NodeKey) -> Option<NodeKey> {
        None
    }
    fn next_attribute(&self, _: NodeKey) -> Option<NodeKey> {
        None
    }
    fn in_scope_namespaces(&self, _: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        Vec::new()
    }
    fn string_value(&self, node: NodeKey) -> String {
        if node.0 == 0 {
            (1..=self.n).map(|i| i.to_string()).collect()
        } else {
            node.0.to_string()
        }
    }
    fn base_uri(&self, _: NodeKey) -> Option<Arc<str>> {
        None
    }
    fn document_uri(&self, _: NodeKey) -> Option<Arc<str>> {
        None
    }
    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        a.cmp(&b)
    }
}

fn integer() -> impl Strategy<Value = Integer> {
    prop_oneof![
        any::<i64>().prop_map(Integer::from),
        (any::<i64>(), any::<i64>()).prop_map(|(a, b)| Integer::from(
            BigInt::from(a) * BigInt::from(b) * BigInt::from(i64::MAX)
        )),
    ]
}

fn atomic() -> impl Strategy<Value = AtomicValue> {
    prop_oneof![
        "[a-c]{0,3}".prop_map(AtomicValue::string),
        "[a-c]{0,3}".prop_map(AtomicValue::untyped),
        any::<bool>().prop_map(AtomicValue::boolean),
        integer().prop_map(AtomicValue::integer),
        (integer(), 0u32..6).prop_map(|(m, s)| AtomicValue::decimal(Decimal::new(m, s))),
        any::<f64>().prop_map(AtomicValue::double),
        any::<f32>().prop_map(AtomicValue::float),
        (-4i32..4).prop_map(|i| AtomicValue::double(f64::from(i) / 2.0)),
    ]
}

fn leaf_item(tree: Arc<FlatTree>) -> impl Strategy<Value = Item> {
    prop_oneof![
        4 => atomic().prop_map(Item::from),
        1 => (0..=tree.n).prop_map(move |k| {
            let src: Arc<dyn TreeSource> = tree.clone();
            Item::from(NodeHandle::new(src, NodeKey(k)))
        }),
    ]
}

fn item() -> impl Strategy<Value = Item> {
    let tree = Arc::new(FlatTree {
        id: TreeId::fresh(),
        n: 5,
    });
    leaf_item(tree).prop_recursive(2, 16, 4, |inner| {
        prop_oneof![
            prop::collection::vec(prop::collection::vec(inner.clone(), 0..3), 0..3).prop_map(
                |members| Item::from(
                    members
                        .into_iter()
                        .map(Sequence::from)
                        .collect::<XdmArray>()
                )
            ),
            prop::collection::vec((atomic(), prop::collection::vec(inner, 0..3)), 0..3).prop_map(
                |entries| Item::from(
                    entries
                        .into_iter()
                        .map(|(k, v)| (k, Sequence::from(v)))
                        .collect::<XdmMap>()
                )
            ),
        ]
    })
}

fn items() -> impl Strategy<Value = Vec<Item>> {
    prop::collection::vec(item(), 0..8)
}

fn hash_of<T: Hash>(t: &T) -> u64 {
    let mut h = DefaultHasher::new();
    t.hash(&mut h);
    h.finish()
}

proptest! {
    #[test]
    fn construction_paths_agree(v in items()) {
        let from_vec = Sequence::from(v.clone());
        let from_iter: Sequence = v.iter().cloned().collect();
        let mut b = SequenceBuilder::new();
        for i in &v {
            b.push(i.clone());
        }
        let built = b.build();
        let folded = v.iter().fold(Sequence::empty(), |acc, i| acc.concat(&Sequence::one(i.clone())));
        prop_assert_eq!(from_vec.as_slice(), v.as_slice());
        prop_assert_eq!(&from_vec, &from_iter);
        prop_assert_eq!(&from_vec, &built);
        prop_assert_eq!(&from_vec, &folded);
        prop_assert_eq!(from_vec.len(), v.len());
        prop_assert_eq!(from_vec.is_empty(), v.is_empty());
        prop_assert_eq!(from_vec.as_singleton().is_some(), v.len() == 1);
    }

    #[test]
    fn concat_is_associative_and_flattens(a in items(), b in items(), c in items()) {
        let (sa, sb, sc) = (Sequence::from(a.clone()), Sequence::from(b.clone()), Sequence::from(c.clone()));
        let left = sa.concat(&sb).concat(&sc);
        let right = sa.concat(&sb.concat(&sc));
        prop_assert_eq!(&left, &right);
        let flat: Vec<Item> = a.into_iter().chain(b).chain(c).collect();
        prop_assert_eq!(left.as_slice(), flat.as_slice());
        prop_assert_eq!(sa.concat(&Sequence::empty()), sa.clone());
        prop_assert_eq!(Sequence::empty().concat(&sa), sa);
    }

    #[test]
    fn subsequence_matches_slicing(v in items(), start in 0usize..10, len in 0usize..10) {
        let s = Sequence::from(v.clone());
        let sub = s.subsequence(start, len);
        let lo = start.min(v.len());
        let hi = start.saturating_add(len).min(v.len());
        prop_assert_eq!(sub.as_slice(), &v[lo..hi]);
        // Nested subsequences compose.
        let inner = sub.subsequence(1, 2);
        let lo2 = (lo + 1).min(hi);
        let hi2 = (lo + 3).min(hi);
        prop_assert_eq!(inner.as_slice(), &v[lo2..hi2]);
    }

    #[test]
    fn equality_is_an_equivalence(a in items(), b in items()) {
        let (sa, sb) = (Sequence::from(a.clone()), Sequence::from(b.clone()));
        prop_assert_eq!(&sa, &sa.clone());
        prop_assert_eq!(sa == sb, sb == sa);
        prop_assert_eq!(sa == sb, a == b);
    }

    #[test]
    fn same_key_is_consistent_with_hash(a in atomic(), b in atomic()) {
        let (ka, kb) = (MapKey::new(a.clone()), MapKey::new(b));
        prop_assert_eq!(&ka, &MapKey::new(a));
        if ka == kb {
            prop_assert_eq!(hash_of(&ka), hash_of(&kb));
        }
    }

    #[test]
    fn numeric_keys_match_across_types(i in -1_000_000i64..1_000_000) {
        let k = MapKey::new(AtomicValue::integer(i));
        prop_assert_eq!(&k, &MapKey::new(AtomicValue::decimal(Decimal::from(i))));
        prop_assert_eq!(&k, &MapKey::new(AtomicValue::double(i as f64)));
        prop_assert_eq!(hash_of(&k), hash_of(&MapKey::new(AtomicValue::double(i as f64))));
    }

    #[test]
    fn map_keeps_one_entry_per_key(entries in prop::collection::vec((atomic(), atomic()), 0..12)) {
        let map: XdmMap = entries.iter().map(|(k, v)| (k.clone(), Sequence::from(v.clone()))).collect();
        for (k, _) in &entries {
            // The last entry with the same key wins.
            let last = entries.iter().rev().find(|(k2, _)| MapKey::new(k2.clone()) == MapKey::new(k.clone()));
            let expected = last.map(|(_, v)| Sequence::from(v.clone()));
            prop_assert_eq!(map.get(k), expected.as_ref());
        }
        let distinct: std::collections::HashSet<MapKey> = entries.iter().map(|(k, _)| MapKey::new(k.clone())).collect();
        prop_assert_eq!(map.len(), distinct.len());
    }

    #[test]
    fn decimal_order_matches_exact_f64_order(a in -1e6f64..1e6, b in -1e6f64..1e6) {
        let (da, db) = (Decimal::from_f64_exact(a), Decimal::from_f64_exact(b));
        prop_assert_eq!(da.partial_cmp(&db), a.partial_cmp(&b));
    }
}

#[test]
fn nodes_compare_by_identity_and_document_order() {
    let t1: Arc<dyn TreeSource> = Arc::new(FlatTree {
        id: TreeId::fresh(),
        n: 3,
    });
    let t2: Arc<dyn TreeSource> = Arc::new(FlatTree {
        id: TreeId::fresh(),
        n: 3,
    });
    let a = NodeHandle::new(Arc::clone(&t1), NodeKey(1));
    let b = NodeHandle::new(Arc::clone(&t1), NodeKey(2));
    let c = NodeHandle::new(Arc::clone(&t2), NodeKey(1));
    assert_eq!(a, NodeHandle::new(Arc::clone(&t1), NodeKey(1)));
    assert_ne!(a, c);
    assert!(a < b);
    assert!(b < c, "nodes of an earlier tree come first");
    let root = a.root();
    let kids: Vec<_> = root.children().map(|n| n.key().0).collect();
    assert_eq!(kids, vec![1, 2, 3]);
    assert_eq!(b.parent(), Some(root.clone()));
    assert_eq!(root.string_value(), "123");
}

#[test]
fn nodes_sent_to_another_thread_are_the_same_nodes_there() {
    let t1: Arc<dyn TreeSource> = Arc::new(FlatTree {
        id: TreeId::fresh(),
        n: 3,
    });
    let t2: Arc<dyn TreeSource> = Arc::new(FlatTree {
        id: TreeId::fresh(),
        n: 2,
    });
    let nodes: Sequence = [
        NodeHandle::new(Arc::clone(&t2), NodeKey(2)),
        NodeHandle::new(Arc::clone(&t1), NodeKey(3)),
        NodeHandle::new(Arc::clone(&t1), NodeKey(0)),
    ]
    .into_iter()
    .map(Item::Node)
    .collect();
    let sent = nodes.to_sent();
    // What the other thread reads of them, and they themselves sent
    // back from it.
    let (read, back) = std::thread::scope(|threads| {
        threads
            .spawn(|| {
                let there = sent.to_local();
                let read: Vec<(u64, String)> = there
                    .iter()
                    .filter_map(Item::as_node)
                    .map(|n| (n.key().0, n.string_value()))
                    .collect();
                // Identity and document order hold there as here.
                let node = |at: usize| there.get(at).and_then(Item::as_node);
                let ordered =
                    node(1) < node(0) && node(2) == node(1).map(NodeHandle::root).as_ref();
                (read, ordered.then(|| there.to_sent()))
            })
            .join()
            .expect("the reading thread ends")
    });
    assert_eq!(
        read,
        [
            (2, "2".to_owned()),
            (3, "3".to_owned()),
            (0, "123".to_owned())
        ]
    );
    let back = back
        .expect("nodes keep their identity and order")
        .to_local();
    assert_eq!(back, nodes);
    // A map and an array of nodes go the same way.
    let map: XdmMap = [(AtomicValue::integer(1), nodes.clone())]
        .into_iter()
        .collect();
    let array = XdmArray::from(vec![nodes.clone(), Sequence::empty()]);
    assert_eq!(map.to_sent().to_local(), map);
    assert_eq!(array.to_sent().to_local(), array);
    // The sent form of a node is the node for identity, hashing and
    // document order, so a table every thread reads may be keyed by it.
    let handles: Vec<&NodeHandle> = nodes.iter().filter_map(Item::as_node).collect();
    for a in &handles {
        for b in &handles {
            let (sent_a, sent_b) = (a.to_sent(), b.to_sent());
            assert_eq!(sent_a == sent_b, a == b);
            assert_eq!(sent_a.cmp(&sent_b), a.cmp(b));
            assert_eq!(sent_a == **b, a == b);
        }
        assert_eq!(hash_of(&a.to_sent()), hash_of(*a));
    }
}

#[test]
fn values_are_small() {
    assert!(
        std::mem::size_of::<Item>() <= 40,
        "Item is {} bytes",
        std::mem::size_of::<Item>()
    );
    assert!(
        std::mem::size_of::<Sequence>() <= 48,
        "Sequence is {} bytes",
        std::mem::size_of::<Sequence>()
    );
}

/// A tree that lends no values and does not know which elements declare
/// namespaces gives the answers that are always right.
#[test]
fn a_tree_without_the_shortcuts_owns_its_string_values() {
    let tree: Arc<dyn TreeSource> = Arc::new(FlatTree {
        id: TreeId::fresh(),
        n: 3,
    });
    for key in 0..=3 {
        let node = NodeHandle::new(Arc::clone(&tree), NodeKey(key));
        assert_eq!(tree.string_value_ref(node.key()), None);
        let value = node.string_value_cow();
        assert!(matches!(value, std::borrow::Cow::Owned(_)));
        assert_eq!(value, node.string_value());
        assert!(node.declares_namespaces());
    }
}
