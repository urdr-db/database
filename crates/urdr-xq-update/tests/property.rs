//! Random pending update lists against a reference (U-02): applying a
//! list gives the same tree as building the expected result from scratch.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::HashMap;

use proptest::prelude::*;
use urdr_xdm::{Item, NodeHandle, NodeKind, QName, Sequence};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_serialize::{Params, serialize};
use urdr_xq_update::{InsertPlace, PendingUpdates, Primitive, apply};

/// An element of the reference model.
#[derive(Debug, Clone)]
struct El {
    name: String,
    children: Vec<El>,
}

fn element() -> impl Strategy<Value = El> {
    let name = prop::sample::select(vec!["a", "b", "c", "d"]).prop_map(str::to_owned);
    let leaf = name.clone().prop_map(|name| El {
        name,
        children: Vec::new(),
    });
    leaf.prop_recursive(3, 24, 4, move |inner| {
        (name.clone(), prop::collection::vec(inner, 0..4))
            .prop_map(|(name, children)| El { name, children })
    })
}

fn xml(e: &El, out: &mut String) {
    if e.children.is_empty() {
        out.push_str(&format!("<{}/>", e.name));
        return;
    }
    out.push_str(&format!("<{}>", e.name));
    for c in &e.children {
        xml(c, out);
    }
    out.push_str(&format!("</{}>", e.name));
}

/// One random update: what, the node it targets (an index into the
/// elements in document order), and a number for names and text.
#[derive(Debug, Clone)]
struct Op {
    kind: u8,
    node: usize,
    n: u8,
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    prop::collection::vec(
        (0u8..9, any::<usize>(), any::<u8>()).prop_map(|(kind, node, n)| Op { kind, node, n }),
        0..12,
    )
}

/// What the reference does to one original node.
#[derive(Default)]
struct Edits {
    rename: Option<String>,
    before: Vec<String>,
    after: Vec<String>,
    first: Vec<String>,
    into: Vec<String>,
    last: Vec<String>,
    replace: Option<Vec<String>>,
    content: Option<String>,
    delete: bool,
}

/// The reference result: the original tree with every edit applied, as
/// XQUF 3.0 `upd:applyUpdates` defines it.
fn expected(e: &El, id: &mut usize, edits: &HashMap<usize, Edits>, out: &mut String) {
    let me = *id;
    *id += 1;
    let none = Edits::default();
    let ed = edits.get(&me).unwrap_or(&none);
    let name = ed.rename.clone().unwrap_or_else(|| e.name.clone());
    let mut inner = String::new();
    if let Some(text) = &ed.content {
        inner.push_str(text);
        // Still number the subtree, whose nodes are gone.
        for c in &e.children {
            expected(c, id, edits, &mut String::new());
        }
    } else {
        for n in &ed.first {
            inner.push_str(&format!("<{n}/>"));
        }
        for c in &e.children {
            child(c, id, edits, &mut inner);
        }
        for n in ed.into.iter().chain(&ed.last) {
            inner.push_str(&format!("<{n}/>"));
        }
    }
    if inner.is_empty() {
        out.push_str(&format!("<{name}/>"));
    } else {
        out.push_str(&format!("<{name}>{inner}</{name}>"));
    }
}

fn child(e: &El, id: &mut usize, edits: &HashMap<usize, Edits>, out: &mut String) {
    let me = *id;
    let none = Edits::default();
    let ed = edits.get(&me).unwrap_or(&none);
    for n in &ed.before {
        out.push_str(&format!("<{n}/>"));
    }
    let mut own = String::new();
    expected(e, id, edits, &mut own);
    match &ed.replace {
        Some(names) => {
            for n in names {
                out.push_str(&format!("<{n}/>"));
            }
        }
        None if ed.delete => {}
        None => out.push_str(&own),
    }
    for n in &ed.after {
        out.push_str(&format!("<{n}/>"));
    }
}

fn elements(n: &NodeHandle, out: &mut Vec<NodeHandle>) {
    if n.kind() == NodeKind::Element {
        out.push(n.clone());
    }
    for c in n.children() {
        elements(&c, out);
    }
}

/// A new parentless element named `name`.
fn fresh(name: &str) -> NodeHandle {
    let d = parse_tree(format!("<{name}/>").as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle();
    d.children().next().unwrap()
}

fn show(n: &NodeHandle) -> String {
    let params = Params {
        omit_xml_declaration: true,
        ..Params::default()
    };
    serialize(&Sequence::from(Item::Node(n.clone())), &params).unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn apply_matches_reference(tree in element(), ops in ops()) {
        let mut source = String::new();
        xml(&tree, &mut source);
        let doc = parse_tree(source.as_bytes(), ParseOptions::default()).unwrap().root_handle();
        let mut nodes = Vec::new();
        elements(&doc, &mut nodes);

        let mut pul = PendingUpdates::new();
        let mut edits: HashMap<usize, Edits> = HashMap::new();
        let mut fresh_names = 0;
        let mut name = || {
            fresh_names += 1;
            format!("n{fresh_names}")
        };
        for op in ops {
            let i = op.node % nodes.len();
            let target = nodes[i].clone();
            let ed = edits.entry(i).or_default();
            // The root has no parent: it is only changed in place.
            let root = i == 0;
            match op.kind {
                0 if ed.rename.is_none() => {
                    let n = format!("r{}", op.n % 4);
                    ed.rename = Some(n.clone());
                    pul.push(Primitive::Rename { target, name: QName::local(&n) });
                }
                1 if !root => {
                    ed.delete = true;
                    pul.push(Primitive::Delete { target });
                }
                2 if !root && ed.replace.is_none() => {
                    let names: Vec<String> = (0..op.n % 3).map(|_| name()).collect();
                    let replacement = names.iter().map(|n| fresh(n)).collect();
                    ed.replace = Some(names);
                    pul.push(Primitive::ReplaceNode { target, replacement });
                }
                3 if ed.content.is_none() => {
                    let text = "t".repeat(usize::from(op.n % 3));
                    ed.content = Some(text.clone());
                    pul.push(Primitive::ReplaceElementContent { target, text });
                }
                4..=8 => {
                    let (place, list) = match op.kind {
                        4 if !root => (InsertPlace::Before, &mut ed.before),
                        5 if !root => (InsertPlace::After, &mut ed.after),
                        6 => (InsertPlace::AsFirst, &mut ed.first),
                        7 => (InsertPlace::Into, &mut ed.into),
                        8 => (InsertPlace::AsLast, &mut ed.last),
                        _ => continue,
                    };
                    let names: Vec<String> = (0..1 + op.n % 2).map(|_| name()).collect();
                    let content = names.iter().map(|n| fresh(n)).collect();
                    list.extend(names);
                    pul.push(Primitive::Insert { target, place, content });
                }
                _ => {}
            }
        }

        let mut want = String::new();
        expected(&tree, &mut 0, &edits, &mut want);
        let applied = apply(&pul).unwrap();
        let got = applied.new_root(&doc).map_or_else(|| show(&doc), show);
        prop_assert_eq!(got, want);
    }
}
