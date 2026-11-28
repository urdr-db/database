//! A host may read a document on several threads: the threads it takes
//! for that count under the run's own number and under the host's count
//! over all queries, are never waited for and are given back.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use urdr_xdm::NodeHandle;
use urdr_xml_parse::{ParseOptions, parse_tree};
use urdr_xml_serialize::{Method, Params, serialize};
use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_exec::{
    AvailableDocuments, DynamicContext, DynamicError, SharedCores, evaluate_to_sequence,
    lend_threads,
};
use urdr_xq_plan::lower;
use urdr_xq_syntax::{Language, Version};

/// A host that asks for `most` threads whenever a document is read,
/// and notes how many it got and how many the shared count had free
/// while it held them.
#[derive(Debug)]
struct Reads {
    doc: urdr_xdm::SentNode,
    most: usize,
    shared: Option<Arc<SharedCores>>,
    got: Mutex<Vec<(usize, Option<usize>)>>,
}

impl AvailableDocuments for Reads {
    fn doc(&self, _uri: &str) -> Result<NodeHandle, DynamicError> {
        let lent = lend_threads(self.most);
        let free = self.shared.as_ref().map(|s| s.free());
        self.got.lock().unwrap().push((lent.count(), free));
        // A second ask while the first holds gets what is left.
        let more = lend_threads(self.most);
        self.got.lock().unwrap().push((more.count(), None));
        Ok(self.doc.to_local())
    }

    fn collection(&self, _uri: Option<&str>) -> Result<Vec<NodeHandle>, DynamicError> {
        Ok(Vec::new())
    }

    fn uri_collection(&self, _uri: Option<&str>) -> Result<Vec<String>, DynamicError> {
        Ok(Vec::new())
    }
}

/// What a read of one document got with `cores` for the run and
/// `free` threads in the host's count, asking for `most`.
fn read(cores: Option<usize>, free: Option<usize>, most: usize) -> Vec<(usize, Option<usize>)> {
    let doc = parse_tree(b"<d>7</d>", ParseOptions::default())
        .unwrap()
        .root_handle();
    let shared = free.map(SharedCores::new);
    let reads = Arc::new(Reads {
        doc: doc.to_sent(),
        most,
        shared: shared.clone(),
        got: Mutex::default(),
    });
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let plan = lower(&analyze_query("string(doc('d')/d)", &ctx, &NoModules).unwrap()).unwrap();
    let dc = DynamicContext {
        documents: Some(Arc::clone(&reads) as Arc<dyn AvailableDocuments>),
        cores: cores.and_then(NonZeroUsize::new),
        shared_cores: shared.clone(),
        ..DynamicContext::default()
    };
    let seq = evaluate_to_sequence(&plan, &dc).unwrap();
    assert_eq!(
        serialize(&seq, &Params::for_method(Method::Text)).unwrap(),
        "7"
    );
    // Everything lent is back.
    assert_eq!(shared.map(|s| s.free()), free);
    reads.got.lock().unwrap().clone()
}

#[test]
fn a_read_inside_a_run_takes_threads_under_both_numbers() {
    // The run's own number: its cores less the thread it is on.
    assert_eq!(read(Some(4), None, 8), [(3, None), (0, None)]);
    assert_eq!(read(Some(4), None, 2), [(2, None), (1, None)]);
    // One core, or none said: nothing to lend.
    assert_eq!(read(Some(1), None, 8), [(0, None), (0, None)]);
    assert_eq!(read(None, None, 8), [(0, None), (0, None)]);
    // The host's count over all queries holds too, and shows what is
    // out while it is.
    assert_eq!(read(Some(4), Some(2), 8), [(2, Some(0)), (0, None)]);
    assert_eq!(read(Some(4), Some(64), 8), [(3, Some(61)), (0, None)]);
    assert_eq!(read(Some(4), Some(0), 8), [(0, Some(0)), (0, None)]);
    assert_eq!(read(Some(2), Some(64), 0), [(0, Some(64)), (0, None)]);
}

#[test]
fn nothing_is_lent_where_no_run_calls_its_host() {
    let lent = lend_threads(8);
    assert_eq!(lent.count(), 0);
    drop(lent);
    // After a run has called its host on this thread, too.
    let _ = read(Some(4), None, 8);
    assert_eq!(lend_threads(8).count(), 0);
}

#[test]
fn a_host_takes_threads_of_its_count_outside_a_run() {
    let shared = SharedCores::new(3);
    let first = shared.lend(2);
    assert_eq!((first.count(), shared.free()), (2, 1));
    let second = shared.lend(8);
    assert_eq!((second.count(), shared.free()), (1, 0));
    assert_eq!(shared.lend(1).count(), 0);
    drop(first);
    assert_eq!(shared.free(), 2);
    drop(second);
    assert_eq!(shared.free(), 3);
}
