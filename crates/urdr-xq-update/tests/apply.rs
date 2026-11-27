//! Applying pending update lists to in-memory trees (U-02).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::sync::Arc;

use urdr_xdm::{Item, NodeHandle, NodeKind, QName, Sequence};
use urdr_xml_parse::{ParseOptions, TreeBuilder, parse_to_events, parse_tree};
use urdr_xml_serialize::{Params, serialize};
use urdr_xq_update::{InsertPlace, PendingUpdates, Primitive, apply, document_version};

fn doc(xml: &str) -> NodeHandle {
    parse_tree(xml.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle()
}

/// A parentless element, as a constructor makes it.
fn fragment(xml: &str) -> NodeHandle {
    doc(xml).children().next().unwrap()
}

fn text(t: &str) -> NodeHandle {
    let mut b = TreeBuilder::fragment();
    b.text_root(t).unwrap();
    b.finish().unwrap().root_handle()
}

fn attr(name: &str, value: &str) -> NodeHandle {
    let mut b = TreeBuilder::fragment();
    b.attribute(QName::local(name), value).unwrap();
    b.finish().unwrap().root_handle()
}

fn show(n: &NodeHandle) -> String {
    let params = Params {
        omit_xml_declaration: true,
        ..Params::default()
    };
    serialize(&Sequence::from(Item::Node(n.clone())), &params).unwrap()
}

/// Every element of `root` in document order, then by name.
fn find(root: &NodeHandle, local: &str) -> NodeHandle {
    fn walk(n: &NodeHandle, local: &str) -> Option<NodeHandle> {
        if n.kind() == NodeKind::Element && n.name().is_some_and(|q| q.local_name() == local) {
            return Some(n.clone());
        }
        n.children().find_map(|c| walk(&c, local))
    }
    walk(root, local).unwrap()
}

fn attribute(element: &NodeHandle, local: &str) -> NodeHandle {
    element
        .attributes()
        .find(|a| a.name().is_some_and(|q| q.local_name() == local))
        .unwrap()
}

fn run(root: &NodeHandle, pul: PendingUpdates) -> String {
    let applied = apply(&pul).unwrap();
    show(applied.new_root(root).unwrap())
}

fn code(pul: PendingUpdates) -> &'static str {
    apply(&pul).unwrap_err().code
}

fn list(ps: impl IntoIterator<Item = Primitive>) -> PendingUpdates {
    let mut pul = PendingUpdates::new();
    for p in ps {
        pul.push(p);
    }
    pul
}

#[test]
fn inserts_in_every_place() {
    let d = doc("<r><a/><b/></r>");
    let r = find(&d, "r");
    let a = find(&d, "a");
    let pul = list([
        Primitive::Insert {
            target: a.clone(),
            place: InsertPlace::Before,
            content: vec![fragment("<before/>")],
        },
        Primitive::Insert {
            target: a.clone(),
            place: InsertPlace::After,
            content: vec![fragment("<after/>")],
        },
        Primitive::Insert {
            target: r.clone(),
            place: InsertPlace::AsLast,
            content: vec![fragment("<last/>")],
        },
        Primitive::Insert {
            target: r.clone(),
            place: InsertPlace::Into,
            content: vec![fragment("<into/>")],
        },
        Primitive::Insert {
            target: r.clone(),
            place: InsertPlace::AsFirst,
            content: vec![fragment("<first/>"), text("t")],
        },
        Primitive::Insert {
            target: a,
            place: InsertPlace::AsLast,
            content: vec![text("in a")],
        },
    ]);
    assert_eq!(
        run(&d, pul),
        "<r><first/>t<before/><a>in a</a><after/><b/><into/><last/></r>"
    );
}

#[test]
fn delete_replace_rename_and_values() {
    let d = doc(r#"<r x="1" y="2"><a>old</a><b/><!--c--><?p d?></r>"#);
    let r = find(&d, "r");
    let a = find(&d, "a");
    let b = find(&d, "b");
    let comment = r.children().nth(2).unwrap();
    let pi = r.children().nth(3).unwrap();
    let pul = list([
        Primitive::Delete { target: b.clone() },
        Primitive::ReplaceValue {
            target: attribute(&r, "x"),
            value: "10".into(),
        },
        Primitive::Rename {
            target: attribute(&r, "y"),
            name: QName::local("z"),
        },
        Primitive::ReplaceElementContent {
            target: a.clone(),
            text: "new".into(),
        },
        Primitive::Rename {
            target: a,
            name: QName::local("A"),
        },
        Primitive::ReplaceValue {
            target: comment,
            value: "C".into(),
        },
        Primitive::Rename {
            target: pi.clone(),
            name: QName::local("q"),
        },
        Primitive::ReplaceValue {
            target: pi,
            value: "e".into(),
        },
    ]);
    assert_eq!(
        run(&d, pul),
        r#"<r x="10" z="2"><A>new</A><!--C--><?q e?></r>"#
    );
}

#[test]
fn replace_node_wins_over_delete_and_drops_inner_edits() {
    let d = doc("<r><a><x/></a><b/></r>");
    let a = find(&d, "a");
    let x = find(&d, "x");
    let pul = list([
        Primitive::Delete { target: a.clone() },
        Primitive::Insert {
            target: a.clone(),
            place: InsertPlace::Before,
            content: vec![fragment("<pre/>")],
        },
        Primitive::Rename {
            target: x,
            name: QName::local("y"),
        },
        Primitive::ReplaceNode {
            target: a,
            replacement: vec![fragment("<n1/>"), fragment("<n2/>")],
        },
    ]);
    assert_eq!(run(&d, pul), "<r><pre/><n1/><n2/><b/></r>");
}

#[test]
fn replace_element_content_drops_inserted_children() {
    let d = doc("<r><a>1</a></r>");
    let a = find(&d, "a");
    let pul = list([
        Primitive::Insert {
            target: a.clone(),
            place: InsertPlace::AsLast,
            content: vec![fragment("<gone/>")],
        },
        Primitive::ReplaceElementContent {
            target: a,
            text: String::new(),
        },
    ]);
    assert_eq!(run(&d, pul), "<r><a/></r>");
}

#[test]
fn attributes_insert_replace_and_conflict() {
    let d = doc(r#"<r a="1"/>"#);
    let r = find(&d, "r");
    let pul = list([
        Primitive::InsertAttributes {
            target: r.clone(),
            attributes: vec![attr("b", "2")],
        },
        Primitive::ReplaceNode {
            target: attribute(&r, "a"),
            replacement: vec![attr("c", "3"), attr("d", "4")],
        },
    ]);
    assert_eq!(run(&d, pul), r#"<r c="3" d="4" b="2"/>"#);
    // An attribute of a name the element already has.
    let pul = list([Primitive::InsertAttributes {
        target: r,
        attributes: vec![attr("a", "2")],
    }]);
    assert_eq!(code(pul), "XUDY0021");
}

#[test]
fn adjacent_text_merges() {
    let d = doc("<r>a<x/>b</r>");
    let x = find(&d, "x");
    let r = find(&d, "r");
    let pul = list([Primitive::Delete { target: x }]);
    let applied = apply(&pul).unwrap();
    let new = applied.new_root(&d).unwrap();
    let r2 = find(new, "r");
    assert_eq!(r2.children().count(), 1);
    assert_eq!(r2.string_value(), "ab");
    assert_eq!(r.children().count(), 3, "the old tree is unchanged");
}

#[test]
fn conflicts() {
    let d = doc("<r><a/></r>");
    let a = find(&d, "a");
    let rename = |n: &str| Primitive::Rename {
        target: a.clone(),
        name: QName::local(n),
    };
    assert_eq!(code(list([rename("b"), rename("c")])), "XUDY0015");
    let replace = || Primitive::ReplaceNode {
        target: a.clone(),
        replacement: Vec::new(),
    };
    assert_eq!(code(list([replace(), replace()])), "XUDY0016");
    let content = |t: &str| Primitive::ReplaceElementContent {
        target: a.clone(),
        text: t.into(),
    };
    assert_eq!(code(list([content("1"), content("2")])), "XUDY0017");
    let put = |n: &NodeHandle| Primitive::Put {
        node: n.clone(),
        uri: "/c/d.xml".into(),
    };
    assert_eq!(code(list([put(&a), put(&d)])), "XUDY0031");
}

#[test]
fn namespaces() {
    let d = doc(r#"<r xmlns:p="urn:one"><p:a/><b/></r>"#);
    let a = find(&d, "a");
    let b = find(&d, "b");
    // A new prefix is declared where it is used.
    let pul = list([Primitive::Rename {
        target: b.clone(),
        name: QName::new(Some("urn:two"), Some("q"), "b"),
    }]);
    assert_eq!(
        run(&d, pul),
        r#"<r xmlns:p="urn:one"><p:a/><q:b xmlns:q="urn:two"/></r>"#
    );
    // Renaming an element away from the namespace of a prefix it
    // declares for its own name is fine.
    let own = doc(r#"<r><p:a xmlns:p="urn:one"/></r>"#);
    let pul = list([Primitive::Rename {
        target: find(&own, "a"),
        name: QName::new(Some("urn:two"), Some("p"), "a"),
    }]);
    assert!(run(&own, pul).contains(r#"<p:a xmlns:p="urn:two"/>"#));
    // A prefix it inherits stays in its namespaces whatever it is called,
    // so the new name may not give it another meaning.
    let pul = list([Primitive::Rename {
        target: a,
        name: QName::new(Some("urn:two"), Some("p"), "a"),
    }]);
    assert_eq!(code(pul), "XUDY0023");
    // A prefix bound elsewhere in scope may not change meaning here.
    let pul = list([Primitive::Rename {
        target: b.clone(),
        name: QName::new(Some("urn:two"), Some("p"), "b"),
    }]);
    assert_eq!(code(pul), "XUDY0023");
    // Two updates may not bind one prefix two ways on one element.
    let mut b2 = TreeBuilder::fragment();
    b2.attribute(QName::new(Some("urn:three"), Some("s"), "x"), "1")
        .unwrap();
    let ax = b2.finish().unwrap().root_handle();
    let pul = list([
        Primitive::Rename {
            target: b.clone(),
            name: QName::new(Some("urn:two"), Some("s"), "b"),
        },
        Primitive::InsertAttributes {
            target: b,
            attributes: vec![ax],
        },
    ]);
    assert_eq!(code(pul), "XUDY0024");
}

#[test]
fn parentless_roots() {
    // Copies made by `copy … modify` are often parentless elements.
    let mut b = TreeBuilder::fragment();
    b.start_element(QName::local("e"), Vec::new()).unwrap();
    b.start_element(QName::local("x"), Vec::new()).unwrap();
    b.end().unwrap();
    b.end().unwrap();
    let e = b.finish().unwrap().root_handle();
    assert!(e.parent().is_none());
    let x = find(&e, "x");
    let pul = list([
        Primitive::Rename {
            target: e.clone(),
            name: QName::local("f"),
        },
        Primitive::Delete { target: x },
        // Deleting a node with no parent does nothing.
        Primitive::Delete { target: e.clone() },
    ]);
    assert_eq!(run(&e, pul), "<f/>");
    let a = attr("a", "1");
    let pul = list([Primitive::ReplaceValue {
        target: a.clone(),
        value: "2".into(),
    }]);
    let applied = apply(&pul).unwrap();
    assert_eq!(applied.new_root(&a).unwrap().string_value(), "2");
}

#[test]
fn several_trees_and_document_uri() {
    let one = parse_tree(
        b"<a/>",
        ParseOptions {
            base_uri: Some("/c/one.xml"),
            ..ParseOptions::default()
        },
    )
    .unwrap()
    .root_handle();
    let two = doc("<b/>");
    let pul = list([
        Primitive::Delete {
            target: find(&two, "b"),
        },
        Primitive::Rename {
            target: find(&one, "a"),
            name: QName::local("z"),
        },
    ]);
    let applied = apply(&pul).unwrap();
    assert_eq!(applied.trees.len(), 2);
    let new_one = applied.new_root(&one).unwrap();
    assert_eq!(show(new_one), "<z/>");
    assert_eq!(
        new_one.tree().document_uri(new_one.key()).as_deref(),
        Some("/c/one.xml")
    );
    assert_eq!(show(applied.new_root(&two).unwrap()), "");
    let _ = Arc::strong_count(two.tree());
}

#[test]
fn detached_elements_are_checked_and_stored_nodes_followed() {
    // The element is deleted, but it still exists with two attributes of
    // one name.
    let d = doc("<r><a/></r>");
    let a = find(&d, "a");
    assert_eq!(
        code(list([
            Primitive::InsertAttributes {
                target: a.clone(),
                attributes: vec![attr("x", "1")],
            },
            Primitive::InsertAttributes {
                target: a.clone(),
                attributes: vec![attr("x", "2")],
            },
            Primitive::Delete { target: a.clone() },
        ])),
        "XUDY0021"
    );
    // A node that fn:put stores is followed into the new tree.
    let applied = apply(&list([
        Primitive::Put {
            node: a.clone(),
            uri: "urn:a".into(),
        },
        Primitive::Insert {
            target: a.clone(),
            place: InsertPlace::Into,
            content: vec![fragment("<b/>")],
        },
    ]))
    .unwrap();
    assert_eq!(show(applied.new_node(&a).unwrap()), "<a><b/></a>");
    assert_eq!(show(applied.new_node(&d).unwrap()), "<r><a><b/></a></r>");
}

#[test]
fn document_versions_as_events_with_origins() {
    let root = doc(r#"<r xmlns:p="u"><a x="1">one</a><b/><c>t</c></r>"#);
    let (r, a, b, c) = (
        find(&root, "r"),
        find(&root, "a"),
        find(&root, "b"),
        find(&root, "c"),
    );
    let x = attribute(&a, "x");
    let one = a.children().next().unwrap();
    let pul = list([
        Primitive::Rename {
            target: a.clone(),
            name: QName::local("z"),
        },
        Primitive::ReplaceValue {
            target: one.clone(),
            value: "ONE".into(),
        },
        Primitive::ReplaceValue {
            target: x.clone(),
            value: "9".into(),
        },
        Primitive::InsertAttributes {
            target: b.clone(),
            attributes: vec![attr("y", "2")],
        },
        Primitive::Insert {
            target: b.clone(),
            place: InsertPlace::After,
            content: vec![fragment("<n/>")],
        },
        Primitive::Delete { target: c },
    ]);
    pul.check().unwrap();
    let edits = pul.edits();
    assert_eq!(edits.len(), 1);
    let v = document_version(&edits[0]).unwrap();
    let want = parse_to_events(
        br#"<r xmlns:p="u"><z x="9">ONE</z><b y="2"/><n/></r>"#,
        ParseOptions::default(),
    )
    .unwrap();
    assert_eq!(v.events, want);
    let keys = |ns: &[&NodeHandle]| ns.iter().map(|n| Some(n.key())).collect::<Vec<_>>();
    let mut origins = keys(&[&r, &a, &x, &one, &b]);
    origins.extend([None, None]);
    assert_eq!(v.origins, origins);

    // Only documents become versions.
    let mut builder = TreeBuilder::fragment();
    builder
        .start_element(QName::local("e"), Vec::new())
        .unwrap();
    builder.end().unwrap();
    let e = builder.finish().unwrap().root_handle();
    let edits = list([Primitive::Rename {
        target: e,
        name: QName::local("f"),
    }])
    .edits();
    assert!(document_version(&edits[0]).is_err());
}

/// A list that crosses to another thread asks for the same updates in the
/// same order there (decision `values-per-thread`).
#[test]
fn a_list_sent_to_another_thread_is_the_same_list_there() {
    let d = doc("<r a='1'><x/><y>old</y><z/></r>");
    let r = d.children().next().unwrap();
    let kids: Vec<NodeHandle> = r.children().collect();
    let pul = list(vec![
        Primitive::Insert {
            target: kids[0].clone(),
            place: InsertPlace::Before,
            content: vec![fragment("<new/>"), text("t")],
        },
        Primitive::InsertAttributes {
            target: r.clone(),
            attributes: vec![attr("b", "2")],
        },
        Primitive::ReplaceElementContent {
            target: kids[1].clone(),
            text: "new".into(),
        },
        Primitive::Rename {
            target: kids[0].clone(),
            name: QName::local("first"),
        },
        Primitive::Delete {
            target: kids[2].clone(),
        },
        Primitive::ReplaceValue {
            target: r.attributes().next().unwrap(),
            value: "one".into(),
        },
    ]);
    let sent = pul.to_sent();
    let root = d.to_sent();
    let there = std::thread::scope(|threads| {
        threads
            .spawn(|| {
                let read = sent.to_local();
                assert_eq!(read.primitives().len(), 6);
                run(&root.to_local(), read)
            })
            .join()
            .unwrap()
    });
    assert_eq!(there, run(&d, pul));
    assert!(there.contains("<new/>t<first/><y>new</y>"), "{there}");
}
