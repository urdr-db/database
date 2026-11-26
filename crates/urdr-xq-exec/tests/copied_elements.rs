//! A copy of an element takes two short ways where the source tree
//! allows them: an element that declares no namespace of its own is not
//! asked for its namespaces, and the value of a text node, an attribute,
//! a comment or a processing instruction is read where the tree keeps it
//! (performance review of 25 Nov 2026, finding Q4, stage 5, part 3).
//! The copy must be the one the long way makes. So every case here is
//! copied from the tree as it is parsed, which answers both questions,
//! and from the same tree behind [`Asked`], which answers neither.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::cmp::Ordering;
use std::sync::Arc;

use urdr_xdm::{
    AtomicValue, NodeHandle, NodeKey, NodeKind, QName, TreeId, TreeSource, TypeAnnotation,
};
use urdr_xml_parse::{ParseOptions, Tree, parse_tree};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{DynamicContext, evaluate_to_sequence};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

/// A parsed tree that leaves `declares_namespaces` and
/// `string_value_ref` at their defaults, as a tree that knows neither
/// does: a copy from it goes the long way.
#[derive(Debug)]
struct Asked(Arc<Tree>);

impl TreeSource for Asked {
    fn tree_id(&self) -> TreeId {
        self.0.tree_id()
    }

    fn root(&self) -> NodeKey {
        self.0.root()
    }

    fn kind(&self, node: NodeKey) -> NodeKind {
        self.0.kind(node)
    }

    fn name(&self, node: NodeKey) -> Option<QName> {
        self.0.name(node)
    }

    fn parent(&self, node: NodeKey) -> Option<NodeKey> {
        self.0.parent(node)
    }

    fn first_child(&self, node: NodeKey) -> Option<NodeKey> {
        self.0.first_child(node)
    }

    fn next_sibling(&self, node: NodeKey) -> Option<NodeKey> {
        self.0.next_sibling(node)
    }

    fn first_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.0.first_attribute(node)
    }

    fn next_attribute(&self, node: NodeKey) -> Option<NodeKey> {
        self.0.next_attribute(node)
    }

    fn in_scope_namespaces(&self, node: NodeKey) -> Vec<(Arc<str>, Arc<str>)> {
        self.0.in_scope_namespaces(node)
    }

    fn string_value(&self, node: NodeKey) -> String {
        self.0.string_value(node)
    }

    fn base_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        self.0.base_uri(node)
    }

    fn document_uri(&self, node: NodeKey) -> Option<Arc<str>> {
        self.0.document_uri(node)
    }

    fn compare(&self, a: NodeKey, b: NodeKey) -> Ordering {
        self.0.compare(a, b)
    }

    fn type_annotation(&self, node: NodeKey) -> Option<TypeAnnotation> {
        self.0.type_annotation(node)
    }

    fn typed_value(&self, node: NodeKey) -> Option<Vec<AtomicValue>> {
        self.0.typed_value(node)
    }

    fn nilled(&self, node: NodeKey) -> Option<bool> {
        self.0.nilled(node)
    }

    fn is_id(&self, node: NodeKey) -> bool {
        self.0.is_id(node)
    }

    fn is_idrefs(&self, node: NodeKey) -> bool {
        self.0.is_idrefs(node)
    }

    fn escaping_disabled(&self, node: NodeKey) -> bool {
        self.0.escaping_disabled(node)
    }
}

fn run(q: &str, doc: NodeHandle) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).map_err(|e| e.code().to_string())?;
    let plan = lower(&module).map_err(|e| format!("{e:?}"))?;
    let dc = DynamicContext {
        context_item: Some(doc.into()),
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc).map_err(|e| e.code.to_string())?;
    let mut params = Params::for_method(Method::Xml);
    params.omit_xml_declaration = true;
    Ok(serialize(&seq, &params).unwrap())
}

/// What `expr` gives for the document `xml` as the context item, under
/// the declarations `prolog`: the result as XML, and after it the
/// namespaces in scope at every element of it, which the XML alone does
/// not always tell apart. Asked of the parsed tree and of the same tree
/// behind [`Asked`]; both must agree.
fn copied(prolog: &str, expr: &str, xml: &str) -> Result<String, String> {
    let q = shown(prolog, expr);
    let tree = parse_tree(xml.as_bytes(), ParseOptions::default()).unwrap();
    let asked: Arc<dyn TreeSource> = Arc::new(Asked(Arc::clone(&tree)));
    let long = run(&q, NodeHandle::new(asked, tree.root()));
    let short = run(&q, tree.root_handle());
    assert_eq!(short, long, "{prolog} {expr}\n{xml}");
    short
}

/// The query that gives what [`copied`] compares.
fn shown(prolog: &str, expr: &str) -> String {
    format!(
        "{prolog} let $r := {expr} return ($r, for $e in $r/descendant-or-self::* return \
         string-join(for $p in in-scope-prefixes($e) order by $p \
         return concat($p, '=', namespace-uri-for-prefix($p, $e)), ','))"
    )
}

const MODES: [&str; 4] = [
    "declare copy-namespaces preserve, inherit;",
    "declare copy-namespaces preserve, no-inherit;",
    "declare copy-namespaces no-preserve, inherit;",
    "declare copy-namespaces no-preserve, no-inherit;",
];

#[test]
fn an_element_that_declares_nothing_has_its_parent_s_namespaces() {
    let xml = "<r xmlns='urn:d' xmlns:a='urn:a'><x><a:y a:k='v'><z/></a:y></x></r>";
    // Nothing is declared again below the copied node.
    assert_eq!(
        copied(MODES[0], "<t>{/*}</t>", xml).unwrap(),
        "<t><r xmlns=\"urn:d\" xmlns:a=\"urn:a\"><x><a:y a:k=\"v\"><z/></a:y></x></r></t>\
         xml=http://www.w3.org/XML/1998/namespace \
         =urn:d,a=urn:a,xml=http://www.w3.org/XML/1998/namespace \
         =urn:d,a=urn:a,xml=http://www.w3.org/XML/1998/namespace \
         =urn:d,a=urn:a,xml=http://www.w3.org/XML/1998/namespace \
         =urn:d,a=urn:a,xml=http://www.w3.org/XML/1998/namespace"
    );
    // The new parent's other namespaces reach every element of the copy
    // under `inherit`, and none of them under `no-inherit`.
    let inherit = copied(MODES[0], "<t xmlns:c='urn:c'>{/*}</t>", xml).unwrap();
    assert_eq!(inherit.matches("c=urn:c").count(), 5, "{inherit}");
    let apart = copied(MODES[1], "<t xmlns:c='urn:c'>{/*}</t>", xml).unwrap();
    assert_eq!(apart.matches("c=urn:c").count(), 1, "{apart}");
    assert_eq!(apart.matches("a=urn:a").count(), 4, "{apart}");
    // Without `preserve` only what the names use is kept: `a:y` has no
    // default namespace, and `z` below it has its own again.
    let used = copied(MODES[2], "<t>{/*}</t>", xml).unwrap();
    assert_eq!(used.matches("a=urn:a").count(), 1, "{used}");
    assert_eq!(used.matches("=urn:d,").count(), 3, "{used}");
    assert!(
        used.contains("<a:y xmlns:a=\"urn:a\" xmlns=\"\" a:k=\"v\"><z xmlns=\"urn:d\"/></a:y>"),
        "{used}"
    );
}

#[test]
fn an_element_that_declares_again_is_asked() {
    // Below a prefix bound anew, a default namespace taken away and one
    // given back, the elements without declarations follow their parents.
    let xml = "<r xmlns='urn:d' xmlns:a='urn:a'>\
               <x xmlns:a='urn:a2'><a:y><z/></a:y></x>\
               <w xmlns=''><v><u xmlns='urn:d'><s/></u></v></w>\
               </r>";
    for mode in MODES {
        let out = copied(mode, "<t xmlns:a='urn:other' xmlns='urn:e'>{/*}</t>", xml).unwrap();
        assert!(out.starts_with("<t "), "{out}");
    }
    let out = copied(MODES[0], "<t>{/*}</t>", xml).unwrap();
    assert_eq!(
        out.split(' ').next_back(),
        Some("=urn:d,a=urn:a,xml=http://www.w3.org/XML/1998/namespace"),
        "{out}"
    );
    assert!(
        out.contains("<w xmlns=\"\"><v><u xmlns=\"urn:d\"><s/></u></v></w>"),
        "{out}"
    );
    assert!(
        out.contains("<x xmlns:a=\"urn:a2\"><a:y><z/></a:y></x>"),
        "{out}"
    );
}

#[test]
fn an_element_in_no_namespace_is_copied_below_a_default_one() {
    // The copied element is in no namespace where its new parent has a
    // default one: under `no-inherit` the copy undeclares it, and so
    // must the elements below, each for itself.
    let xml = "<r><x><y/></x><a:z xmlns:a='urn:a'><w/></a:z></r>";
    for mode in MODES {
        let out = copied(mode, "<t xmlns='urn:e' xmlns:a='urn:a'>{/*}</t>", xml).unwrap();
        assert!(
            out.starts_with("<t xmlns=\"urn:e\" xmlns:a=\"urn:a\"><r xmlns=\"\">"),
            "{out}"
        );
        assert!(!out.contains("=urn:e,a=urn:a,xml=http://www.w3.org/XML/1998/namespace =urn:e"));
    }
    // A prefixed element below a new parent that binds its prefix to
    // another namespace: with `preserve` the element below it keeps the
    // binding of its parent, without it the binding of the new parent
    // comes back.
    for mode in &MODES[..2] {
        let out = copied(mode, "<a:t xmlns:a='urn:other'>{/*/*}</a:t>", xml).unwrap();
        assert!(out.contains("<a:z xmlns:a=\"urn:a\"><w/></a:z>"), "{out}");
    }
    let out = copied(MODES[2], "<a:t xmlns:a='urn:other'>{/*/*}</a:t>", xml).unwrap();
    assert!(
        out.contains("<a:z xmlns:a=\"urn:a\"><w xmlns:a=\"urn:other\"/></a:z>"),
        "{out}"
    );
}

#[test]
fn values_are_copied_as_they_are() {
    let xml = "<r k='a &amp; b' xml:id=' i '>one &lt; two<!-- c --><?p  d ?>\
               <x a='&#10;'>\u{e9}\u{1F600}</x><y></y> tail </r>";
    for mode in [
        "",
        "declare construction preserve;",
        "declare boundary-space preserve;",
    ] {
        let out = copied(mode, "<t>{/*}</t>", xml).unwrap();
        assert!(
            out.starts_with(
                "<t><r k=\"a &amp; b\" xml:id=\"i\">one &lt; two<!-- c --><?p d ?>\
                 <x a=\"&#xA;\">\u{e9}\u{1F600}</x><y/> tail </r></t>"
            ),
            "{out}"
        );
        // Each kind of node copied on its own.
        let parts = copied(
            mode,
            "<t>{/*/@k, /*/x/@a, /*/text()[1], /*/comment(), /*/processing-instruction()}</t>",
            xml,
        )
        .unwrap();
        assert!(
            parts.starts_with("<t k=\"a &amp; b\" a=\"&#xA;\">one &lt; two<!-- c --><?p d ?></t>"),
            "{parts}"
        );
    }
}

#[test]
fn a_copy_under_preserve_keeps_the_ids_a_dtd_declares() {
    // The nodes of a tree that was not validated are untyped, and a DTD
    // may still have made some of them IDs and IDREFs: whether a copied
    // node needs a record of its type is asked of each of them, before
    // its typed value is read.
    let xml = "<!DOCTYPE r [<!ATTLIST e id ID #IMPLIED ref IDREF #IMPLIED>]>\
               <r><e id='a'/><e id='b' ref='a'>text</e><e ref='b'/></r>";
    let tree = parse_tree(xml.as_bytes(), ParseOptions::default()).unwrap();
    let asked = |prolog: &str| {
        let q = format!(
            "{prolog} let $d := document {{ /* }} return \
             (count(id('a', $d)), count(id('a b', $d)), count(idref('a', $d)), \
              count(idref('b', $d)), id('b', $d)/string(), count($d//e))"
        );
        let long: Arc<dyn TreeSource> = Arc::new(Asked(Arc::clone(&tree)));
        let long = run(&q, NodeHandle::new(long, tree.root())).unwrap();
        assert_eq!(run(&q, tree.root_handle()).unwrap(), long);
        long
    };
    assert_eq!(asked("declare construction preserve;"), "1 2 1 1 text 3");
    // Under `strip` a copy in XQuery keeps only `xml:id`.
    assert_eq!(asked("declare construction strip;"), "0 0 0 0 3");
}

/// A source of numbers that gives the same ones every run.
struct Numbers(u64);

impl Numbers {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % n
    }

    /// An element with declarations, a name and attributes that use what
    /// is in scope, and children, written to `out`.
    fn element(&mut self, scope: &[(&'static str, &'static str)], depth: u64, out: &mut String) {
        const DECLARATIONS: [(&str, &str); 6] = [
            ("", "urn:d1"),
            ("", "urn:d2"),
            ("", ""),
            ("a", "urn:a1"),
            ("a", "urn:a2"),
            ("b", "urn:b1"),
        ];
        let mut scope = scope.to_vec();
        let mut declared = String::new();
        let mut seen: Vec<&str> = Vec::new();
        for (prefix, uri) in DECLARATIONS {
            if self.below(5) == 0 && !seen.contains(&prefix) {
                seen.push(prefix);
                scope.retain(|(p, _)| *p != prefix);
                scope.push((prefix, uri));
                declared.push_str(&match prefix {
                    "" => format!(" xmlns='{uri}'"),
                    _ => format!(" xmlns:{prefix}='{uri}'"),
                });
            }
        }
        let prefixes: Vec<&str> = scope
            .iter()
            .filter(|(p, _)| !p.is_empty())
            .map(|(p, _)| *p)
            .collect();
        let pick = |numbers: &mut Numbers| match prefixes.as_slice() {
            [] => String::new(),
            some => match numbers.below(some.len() as u64 + 2) as usize {
                i if i < some.len() => format!("{}:", some[i]),
                _ => String::new(),
            },
        };
        let name = format!("{}{}", pick(self), ["x", "y", "z"][self.below(3) as usize]);
        out.push_str(&format!("<{name}{declared}"));
        // Two attributes of one element never share a local name, so
        // none is given twice.
        for local in ["k", "m"] {
            if self.below(3) == 0 {
                out.push_str(&format!(" {}{local}='v'", pick(self)));
            }
        }
        out.push('>');
        if depth < 4 {
            for _ in 0..self.below(4) {
                match self.below(4) {
                    0 => out.push_str("text"),
                    _ => self.element(&scope, depth + 1, out),
                }
            }
        }
        out.push_str(&format!("</{name}>"));
    }
}

#[test]
fn copies_of_many_documents_are_those_of_the_long_way() {
    let targets = [
        "<t>{/*}</t>",
        "<t xmlns='urn:d2' xmlns:a='urn:a2' xmlns:c='urn:c'>{/*}</t>",
        "<a:t xmlns:a='urn:a1'><in xmlns:b='urn:b9' xmlns='urn:d1'>{//*}</in></a:t>",
        "document { /* }",
        "<t xmlns:b='urn:b1'>{/}</t>",
        "<t xmlns='urn:d1'>{/*/*/*}</t>",
    ];
    let mut answers = 0;
    for seed in 0..80 {
        let mut xml = String::new();
        Numbers(seed).element(&[], 0, &mut xml);
        for mode in MODES {
            for construction in ["", "declare construction preserve;"] {
                let prolog = format!("{mode} {construction}");
                for target in targets {
                    // `copied` compares the two ways; an error must be
                    // the same error.
                    if copied(&prolog, target, &xml).is_ok() {
                        answers += 1;
                    }
                }
                // The same document written as a constructor: the tree
                // the query builds for the variable is copied as the
                // parsed one is. Under `construction preserve` it is a
                // tree with types of its own.
                let built = run(
                    &shown(&prolog, &format!("(let $s := {xml} return <t>{{$s}}</t>)")),
                    parse_tree(b"<none/>", ParseOptions::default())
                        .unwrap()
                        .root_handle(),
                );
                assert_eq!(built, copied(&prolog, targets[0], &xml), "{prolog}\n{xml}");
            }
        }
    }
    // Most copies succeed: the documents are well formed, and only a
    // clash of a copied attribute's prefix can fail.
    assert!(answers > 3000, "{answers}");
}
