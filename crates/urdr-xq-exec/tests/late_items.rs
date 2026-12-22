//! Collections whose documents the host reads when a query comes to them
//! (`AvailableDocuments::collection_late`, `LateItems`): a query gives
//! what it gives with every document at hand, on one thread and on
//! four, and lets go of each document before it goes on.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use urdr_xdm::{NodeHandle, SentNode, TreeSource};
use urdr_xml_parse::ParseOptions;
use urdr_xml_parse::tree::parse_tree;
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{
    AvailableDocuments, DynamicContext, DynamicError, LateItems, evaluate_to_sequence,
};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Span, Version};

const DOCS: usize = 20;

/// Which document cannot be read, in a collection named `broken`.
const BROKEN: usize = 12;

fn document(n: usize) -> NodeHandle {
    let entries: String = (0..4)
        .map(|e| {
            format!(
                "<e id='{n}-{e}'><l>{}</l><e id='{n}-{e}i'><l>x</l></e></e>",
                (n * 7 + e * 3) % 5
            )
        })
        .collect();
    let text = format!("<d n='{n}'>{entries}</d>");
    parse_tree(text.as_bytes(), ParseOptions::default())
        .unwrap()
        .root_handle()
}

/// The documents a query has read, and how many of them it held at most.
#[derive(Debug, Default)]
struct Reads {
    trees: Mutex<Vec<Weak<dyn TreeSource>>>,
    made: AtomicUsize,
    most: AtomicUsize,
}

/// A collection that is read late: from documents made before, so that
/// every read gives the same nodes, or each made as it is read.
#[derive(Debug)]
struct Collection {
    made: Option<Vec<SentNode>>,
    broken: bool,
    reads: Arc<Reads>,
}

impl LateItems for Collection {
    fn len(&self) -> usize {
        DOCS
    }

    fn read(&self, at: usize, most: usize) -> Result<Vec<NodeHandle>, DynamicError> {
        assert!(most > 0);
        if at >= DOCS {
            return Ok(Vec::new());
        }
        if self.broken && at == BROKEN {
            return Err(DynamicError::w3c("FODC0002", "gone", Span::default()));
        }
        if let Some(made) = &self.made {
            return Ok(vec![made[at].to_local()]);
        }
        let node = document(at);
        let mut trees = self.reads.trees.lock().unwrap();
        trees.retain(|t| t.strong_count() > 0);
        trees.push(Arc::downgrade(node.tree()));
        self.reads.made.fetch_add(1, Ordering::Relaxed);
        self.reads.most.fetch_max(trees.len(), Ordering::Relaxed);
        Ok(vec![node])
    }
}

/// The host's documents: `late` says whether it gives its collection late.
#[derive(Debug)]
struct Host {
    late: bool,
    made: Option<Vec<SentNode>>,
    reads: Arc<Reads>,
}

impl AvailableDocuments for Host {
    fn doc(&self, uri: &str) -> Result<NodeHandle, DynamicError> {
        Ok(self.made.as_ref().unwrap()[uri.parse::<usize>().unwrap()].to_local())
    }

    fn collection(&self, uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        assert!(!self.late, "the collection is read late");
        if uri == Some("broken") {
            return Err(DynamicError::w3c("FODC0002", "gone", Span::default()));
        }
        let made = self.made.as_ref().unwrap();
        Ok(made.iter().map(SentNode::to_local).collect())
    }

    fn uri_collection(&self, _: Option<&str>) -> Result<Vec<String>, DynamicError> {
        Ok(Vec::new())
    }

    fn collection_late(&self, uri: Option<&str>) -> Option<Arc<dyn LateItems>> {
        self.late.then(|| {
            Arc::new(Collection {
                made: self.made.clone(),
                broken: uri == Some("broken"),
                reads: Arc::clone(&self.reads),
            }) as Arc<dyn LateItems>
        })
    }
}

fn run(q: &str, cores: usize, host: Host) -> Result<String, String> {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query(q, &ctx, &NoModules).unwrap()).unwrap();
    let dc = DynamicContext {
        documents: Some(Arc::new(host)),
        cores: NonZeroUsize::new(cores),
        // Threads for every loop, however short.
        cores_from: Some(0),
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc).map_err(|e| e.code.to_string())?;
    let mut params = Params::for_method(Method::Adaptive);
    params.item_separator = Some(" ".into());
    Ok(serialize(&seq, &params).unwrap())
}

#[test]
fn a_late_collection_gives_what_one_at_hand_gives() {
    let made: Vec<_> = (0..DOCS).map(|n| document(n).to_sent()).collect();
    for q in [
        "collection('c')/d/@n/string()",
        "collection('c')//e/@id/string()",
        "collection('c')//e//l/string()",
        "collection('c')//e/ancestor-or-self::*/name()",
        "collection('c')//l[. = '3']/../@id/string()",
        "collection('c')//e[last()]/preceding::l[1]/string()",
        "collection('c')//e/(.., l)/name()",
        "(collection('c')//e)[position() = (3, 50, 90)]/ancestor::d/@n/string()",
        "collection('c')//e[1]/root()/d/@n/string()",
        "collection('c')[last()]/d/@n/string()",
        "collection('c')[7]/d/@n/string()",
        "collection('c') ! position()",
        "for $d at $i in collection('c') return ($i, count($d//e[l = '2']))",
        "for $d in collection('c'), $e in $d//e[l = '4'] return $e/@id/string()",
        "for $e in collection('c')//e order by $e/l, $e/@id return $e/@id/string()",
        "for $i in 0 to 4 return count(collection('c')//e[l = string($i)])",
        "for $i in 0 to 4 return collection('c')//e/l[. = string($i)]/../@id/string()",
        "collection('c')//e/(if (l = '1') then 1 else ())",
        "some $d in collection('c') satisfies $d is doc('13')",
        "count(collection('c')//e | doc('3')//e)",
        "count(collection('c')//none/..)",
        "empty(collection('c')//none)",
        "collection('c')//e/@n/../l/string()",
        "collection('c')/d/e/following-sibling::e[1]/@id/string()",
    ] {
        let host = |late| Host {
            late,
            made: Some(made.clone()),
            reads: Arc::default(),
        };
        let expected = run(q, 1, host(false));
        assert!(expected.is_ok(), "{q}: {expected:?}");
        for cores in [1, 4] {
            assert_eq!(run(q, cores, host(true)), expected, "{cores} threads: {q}");
        }
    }
}

#[test]
fn an_input_that_is_no_node_fails_as_before() {
    let made: Vec<_> = (0..DOCS).map(|n| document(n).to_sent()).collect();
    for q in [
        "collection('c')/string()/a",
        "collection('c')//e/(1, .)",
        "collection('broken')/d/@n/string()",
        "count(collection('broken')//e/..)",
        "for $d in collection('broken') return count($d//e)",
    ] {
        let host = |late| Host {
            late,
            made: Some(made.clone()),
            reads: Arc::default(),
        };
        let expected = run(q, 1, host(false));
        assert!(expected.is_err(), "{q}: {expected:?}");
        for cores in [1, 4] {
            assert_eq!(run(q, cores, host(true)), expected, "{cores} threads: {q}");
        }
    }
}

#[test]
fn a_document_is_let_go_before_the_next() {
    // Each document is made as it is read, so a second read would give
    // other nodes: these queries read each once, on one thread.
    for (q, most, made) in [
        ("count(collection('c')//e[l = '3'])", 3, DOCS),
        ("count(collection('c')//e//l)", 3, DOCS),
        // Each step that sorts holds the next document too.
        ("count(collection('c')//e/l/ancestor::d)", 4, DOCS),
        ("sum(collection('c') ! count(.//e))", 3, DOCS),
        (
            "sum(for $d in collection('c') return count($d//e))",
            3,
            DOCS,
        ),
        (
            "sum(for $e in collection('c')//e return string-length($e))",
            3,
            DOCS,
        ),
        ("string((collection('c')//e/..)[1]/@n)", 3, 3),
        ("exists(collection('c')//e//l)", 3, 3),
        // This one has to hold them all.
        ("count(reverse(collection('c')))", DOCS, DOCS),
    ] {
        let reads = Arc::new(Reads::default());
        let host = Host {
            late: true,
            made: None,
            reads: Arc::clone(&reads),
        };
        let got = run(q, 1, host);
        assert!(got.is_ok(), "{q}: {got:?}");
        let held = reads.most.load(Ordering::Relaxed);
        assert!(held <= most, "{q} held {held}");
        let read = reads.made.load(Ordering::Relaxed);
        assert!(read <= made, "{q} read {read}");
    }
}
