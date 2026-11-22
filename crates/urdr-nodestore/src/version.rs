//! What a new version of a document keeps from the old one besides
//! labels (U-03): the markup XDM does not model (invariant 21), where the
//! nodes it belongs to did not change.

use std::collections::HashMap;

use urdr_xdm::TreeSource;

use crate::doc::StoredDocument;
use crate::ordpath::OrdPath;
use crate::record::{Body, Record, Segment};

/// Gives the kept nodes of `records` the markup they had in `old` when
/// their content is unchanged: a text node keeps its entity references
/// and CDATA sections, an attribute its written form, an element whose
/// declarations are the same set keeps their order, and an element that
/// had and has no content keeps `<a></a>` or `<a/>` (the events of a tree
/// mark every element without content as `<a/>`). When the new version has no
/// markup outside the document element, it keeps the old one's: what came
/// before the first node (the XML and document type declarations) stays
/// first, and the rest stays in front of the node it preceded, or at the
/// end.
pub(crate) fn keep_markup(records: &mut Vec<Record>, old: &StoredDocument) {
    for r in records.iter_mut() {
        let Some(label) = &r.label else { continue };
        let Some(was) = old.record(label) else {
            continue;
        };
        match (&mut r.body, &was.body) {
            (Body::Text(new), Body::Text(old)) => {
                if chars(new) == chars(old) {
                    new.clone_from(old);
                }
            }
            (
                Body::Attribute {
                    name,
                    value,
                    raw,
                    specified,
                },
                Body::Attribute {
                    name: old_name,
                    value: old_value,
                    raw: old_raw,
                    specified: old_specified,
                },
            ) if name == old_name && value == old_value => {
                raw.clone_from(old_raw);
                *specified = *old_specified;
            }
            (
                Body::Element {
                    namespaces, empty, ..
                },
                Body::Element {
                    namespaces: old_namespaces,
                    empty: old_empty,
                    ..
                },
            ) => {
                // An element that had no content either keeps how it was
                // written; `empty` is all a tree can say.
                if *empty
                    && old
                        .find(label)
                        .is_some_and(|k| old.first_child(k).is_none())
                {
                    *empty = *old_empty;
                }
                let mut a = namespaces.clone();
                let mut b = old_namespaces.clone();
                a.sort();
                b.sort();
                if a == b {
                    namespaces.clone_from(old_namespaces);
                }
            }
            _ => {}
        }
    }
    let top_level = |r: &Record| matches!(r.body, Body::Marker { depth: 0, .. });
    if records.iter().any(top_level) {
        return;
    }
    // The old top-level markers: those before the first node, those in
    // front of each later top-level node, and those at the end.
    let mut first: Vec<Record> = Vec::new();
    let mut before: HashMap<OrdPath, Vec<Record>> = HashMap::new();
    let mut pending: Vec<Record> = Vec::new();
    let mut seen_node = false;
    for r in old.records() {
        match &r.label {
            None if top_level(r) => pending.push(r.clone()),
            Some(l) if l.depth() == 1 => {
                let markers = std::mem::take(&mut pending);
                if seen_node {
                    before.insert(l.clone(), markers);
                } else {
                    first = markers;
                }
                seen_node = true;
            }
            _ => {}
        }
    }
    let mut out = Vec::with_capacity(records.len() + first.len() + pending.len());
    for r in records.drain(..) {
        if let Some(l) = &r.label {
            if l.depth() == 0 {
                out.push(r);
                out.append(&mut first);
                continue;
            }
            if l.depth() == 1
                && let Some(markers) = before.remove(l)
            {
                out.extend(markers);
            }
        }
        out.push(r);
    }
    out.append(&mut pending);
    *records = out;
}

fn chars(segments: &[Segment]) -> String {
    segments.iter().map(Segment::chars).collect()
}
