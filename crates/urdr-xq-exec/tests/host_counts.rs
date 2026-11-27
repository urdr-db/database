//! `fn:count`, `fn:exists` and `fn:empty` of what a host can count
//! without its nodes: a scan from a document function
//! (`IndexResults::scan_count`) and a collection
//! (`AvailableDocuments::collection_count`). Given a number, the
//! evaluator never asks for the nodes; without one it counts them.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use urdr_xdm::{Item, NodeHandle};
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{
    AvailableDocuments, DynamicContext, DynamicError, IndexResults, evaluate_to_sequence,
};
use urdr_xq_plan::{Span, index_scans, lower, use_path_index};
use urdr_xq_syntax::{Language, Version};

/// A host with three documents in collection `c`, which counts the scans
/// in `counts` and the collections in `sizes`, and notes every time it
/// is asked for nodes.
#[derive(Debug, Default)]
struct Host {
    docs: Vec<urdr_xdm::SentNode>,
    counts: HashMap<usize, usize>,
    sizes: HashMap<String, Result<usize, &'static str>>,
    nodes_asked: AtomicUsize,
}

impl Host {
    fn new() -> Self {
        let docs = ["<r><e/><e/></r>", "<r/>", "<r><e/></r>"]
            .map(|x| {
                parse_tree(x.as_bytes(), ParseOptions::default())
                    .unwrap()
                    .root_handle()
                    .to_sent()
            })
            .to_vec();
        Self {
            docs,
            ..Self::default()
        }
    }
}

fn no(what: &str, code: &'static str) -> DynamicError {
    DynamicError::w3c(code, format!("no {what}"), Span::default())
}

impl IndexResults for Host {
    fn scan(&self, _: usize, _: &NodeHandle) -> Option<Box<dyn Iterator<Item = NodeHandle> + '_>> {
        None
    }

    fn scan_source(&self, _: usize) -> Option<Box<dyn Iterator<Item = NodeHandle> + '_>> {
        self.nodes_asked.fetch_add(1, Ordering::Relaxed);
        let found: Vec<NodeHandle> = self
            .docs
            .iter()
            .map(urdr_xdm::SentNode::to_local)
            .flat_map(|d| {
                d.children()
                    .flat_map(|r| r.children().collect::<Vec<_>>())
                    .collect::<Vec<_>>()
            })
            .collect();
        Some(Box::new(found.into_iter()))
    }

    fn scan_count(&self, id: usize) -> Option<usize> {
        self.counts.get(&id).copied()
    }
}

impl AvailableDocuments for Host {
    fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError> {
        Err(no(uri, "FODC0002"))
    }

    fn collection(&self, uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        self.nodes_asked.fetch_add(1, Ordering::Relaxed);
        match uri {
            Some("c") | None => Ok(self.docs.iter().map(urdr_xdm::SentNode::to_local).collect()),
            Some(other) => Err(no(other, "FODC0002")),
        }
    }

    fn collection_count(&self, uri: Option<&str>) -> Option<Result<usize, DynamicError>> {
        let size = self.sizes.get(uri.unwrap_or("(default)"))?;
        Some(size.map_err(|code| no("count", code)))
    }

    fn uri_collection(&self, _: Option<&str>) -> Result<Vec<String>, DynamicError> {
        Ok(Vec::new())
    }
}

/// Runs `q` with `host`: its result, and how often the host was asked
/// for nodes.
fn run(host: Host, q: &str) -> (Result<String, String>, usize) {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = use_path_index(lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap());
    let host = Arc::new(host);
    let dc = DynamicContext {
        index: Some(Arc::clone(&host) as Arc<dyn IndexResults>),
        documents: Some(Arc::clone(&host) as Arc<dyn AvailableDocuments>),
        ..DynamicContext::default()
    };
    let result = evaluate_to_sequence(&plan, &dc)
        .map(|seq| {
            seq.iter()
                .map(|i| match i {
                    Item::Atomic(a) => urdr_xsd_types::to_string(a),
                    Item::Node(n) => n.name().map_or("?".into(), |n| n.local_name().to_owned()),
                    _ => "?".into(),
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .map_err(|e| e.prefixed_code());
    (result, host.nodes_asked.load(Ordering::Relaxed))
}

const COMPAT: &str = "(# urdr:xpath1-compatibility yes #)";

#[test]
fn a_counted_scan_is_never_asked_for_its_nodes() {
    for (n, want) in [
        (3, "3 true false"),
        (0, "0 false true"),
        (40, "40 true false"),
    ] {
        for q in [
            "(count(collection('c')//e), exists(collection('c')//e), empty(collection('c')//e))"
                .to_owned(),
            format!(
                "{COMPAT} {{ (count(collection('c')//e), exists(collection('c')//e), \
                 empty(collection('c')//e)) }}"
            ),
        ] {
            let mut host = Host::new();
            // The three scans are numbered as they come.
            host.counts = (0..3).map(|id| (id, n)).collect();
            assert_eq!(run(host, &q), (Ok(want.to_owned()), 0), "{q}");
        }
    }
    // The plan shows the host exactly these scans.
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let q = "(count(collection('c')//e), exists(collection('c')//e))";
    let plan = use_path_index(lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap());
    let ids: Vec<usize> = index_scans(&plan).iter().map(|s| s.id).collect();
    assert_eq!(ids, [0, 1]);
}

#[test]
fn a_scan_without_a_count_is_counted_from_its_nodes() {
    // No count at all.
    assert_eq!(
        run(Host::new(), "count(collection('c')//e)"),
        (Ok("3".to_owned()), 1)
    );
    // A count for another scan only.
    let mut host = Host::new();
    host.counts.insert(1, 99);
    assert_eq!(
        run(
            host,
            "(exists(collection('c')//e), count(collection('c')//e))"
        ),
        (Ok("true 99".to_owned()), 1)
    );
    // A count is used only where the scan is the whole argument.
    let mut host = Host::new();
    host.counts.insert(0, 99);
    for (q, want) in [
        ("count(collection('c')//e/self::e)", "3"),
        ("count((collection('c')//e, 1))", "4"),
        ("count(collection('c')//e[true()])", "3"),
        ("count#1(collection('c')//e)", "3"),
        ("collection('c')//e ! count(.)", "1 1 1"),
        ("string-join(collection('c')//e ! name(), '')", "eee"),
    ] {
        let mut h = Host::new();
        h.counts.clone_from(&host.counts);
        assert_eq!(run(h, q), (Ok(want.to_owned()), 1), "{q}");
    }
}

/// A scan under the one predicate its value key came from stands for
/// the nodes the predicate keeps (`urdr_xq_plan::exact_scan`): the host's
/// count is theirs, and without one the evaluator filters the nodes.
#[test]
fn a_scan_under_its_value_condition_is_counted_too() {
    let with_count = || {
        let mut host = Host::new();
        host.counts.insert(0, 99);
        host
    };
    for (q, want) in [
        ("count(collection('c')//e[@t = 'x'])", "99"),
        ("count(collection('c')//e['x' = @t])", "99"),
        ("count(collection('c')//e[@t eq 'x'])", "99"),
        ("count(collection('c')//e[starts-with(@t, 'x')])", "99"),
        ("count(collection('c')//e[. = 'x'])", "99"),
        ("count(collection('c')//e[f = 'x'])", "99"),
        ("exists(collection('c')//e[. = 'x'])", "true"),
        ("empty(collection('c')//e[starts-with(., 'x')])", "false"),
    ] {
        for q in [q.to_owned(), format!("{COMPAT} {{ {q} }}")] {
            assert_eq!(run(with_count(), &q), (Ok(want.to_owned()), 0), "{q}");
            // No `e` of the host's documents has a value "x".
            let none = match want {
                "99" => "0",
                "true" => "false",
                _ => "true",
            };
            assert_eq!(run(Host::new(), &q), (Ok(none.to_owned()), 1), "{q}");
        }
    }
    // More than the comparison, or one the index cannot decide: the
    // nodes are filtered, whatever the host counted.
    for q in [
        "count(collection('c')//e[@t = 'x' and true()])",
        "count(collection('c')//e[@t = 'x'][true()])",
        "count(collection('c')//e[f eq 'x'])",
        "count(collection('c')//e[starts-with(f, 'x')])",
        "count(collection('c')//e[@* eq 'x'])",
        "count(collection('c')//e[@t = 'x']/self::e)",
    ] {
        assert_eq!(run(with_count(), q), (Ok("0".to_owned()), 1), "{q}");
    }
}

#[test]
fn a_counted_collection_is_never_asked_for_its_documents() {
    let sized = |sizes: &[(&str, Result<usize, &'static str>)]| {
        let mut host = Host::new();
        host.sizes = sizes.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect();
        host
    };
    for (q, want) in [
        ("count(collection('c'))", "7"),
        ("exists(collection('c'))", "true"),
        ("empty(collection('c'))", "false"),
        ("count(collection('none'))", "0"),
        ("exists(collection('none'))", "false"),
        ("empty(collection('none'))", "true"),
        // No argument, or the empty sequence: the default collection.
        ("count(collection())", "2"),
        ("count(collection(()))", "2"),
        ("count(collection(('c')[1]))", "7"),
        ("let $c := 'c' return count(collection($c)) + 1", "8"),
    ] {
        for q in [q.to_owned(), format!("{COMPAT} {{ {q} }}")] {
            let host = sized(&[("c", Ok(7)), ("none", Ok(0)), ("(default)", Ok(2))]);
            assert_eq!(run(host, &q), (Ok(want.to_owned()), 0), "{q}");
        }
    }
    // The host's error is the call's.
    assert_eq!(
        run(sized(&[("c", Err("FODC0002"))]), "count(collection('c'))"),
        (Err("err:FODC0002".to_owned()), 0)
    );
    // The argument fails as it does for the call itself.
    assert_eq!(
        run(sized(&[("c", Ok(7))]), "count(collection(('c', 'd')))").0,
        Err("err:XPTY0004".to_owned())
    );
    assert_eq!(
        run(sized(&[("c", Ok(7))]), "count(collection(1 div 0))").0,
        Err("err:FOAR0001".to_owned())
    );
    // In XPath 1.0 compatibility mode the first of several is taken.
    assert_eq!(
        run(
            sized(&[("c", Ok(7))]),
            &format!("{COMPAT} {{ count(collection(('c', 'd'))) }}")
        ),
        (Ok("7".to_owned()), 0)
    );
}

#[test]
fn a_collection_without_a_count_is_counted_from_its_documents() {
    for (q, want) in [
        ("count(collection('c'))", Ok("3")),
        ("exists(collection('c'))", Ok("true")),
        ("empty(collection('c'))", Ok("false")),
        ("count(collection())", Ok("3")),
        ("count(collection('nowhere'))", Err("err:FODC0002")),
        ("exists(collection('nowhere'))", Err("err:FODC0002")),
    ] {
        let want = want.map(str::to_owned).map_err(str::to_owned);
        // Asked once: the argument is not evaluated a second time.
        assert_eq!(run(Host::new(), q), (want, 1), "{q}");
    }
    // A count is used only where the collection is the whole argument.
    let mut host = Host::new();
    host.sizes.insert("c".to_owned(), Ok(99));
    assert_eq!(
        run(host, "count(collection('c')/r)"),
        (Ok("3".to_owned()), 1)
    );
    // Without a host at all, the call fails as before.
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query("count(collection('c'))", &ctx, &NoModules).unwrap()).unwrap();
    let e = evaluate_to_sequence(&plan, &DynamicContext::default()).unwrap_err();
    assert_eq!(e.prefixed_code(), "err:FODC0002");
}
