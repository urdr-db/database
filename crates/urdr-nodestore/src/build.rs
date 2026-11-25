//! Turns parser events into records with ORDPATH labels.

use std::collections::HashMap;

use urdr_xml_parse::{Event, ParseOptions, Parser, QName};

use crate::error::{NodeStoreError, Result};
use crate::names::Name;
use crate::ordpath::OrdPath;
use crate::record::{Body, Doctype, Record, Segment, XmlDeclaration};

fn name_of(q: QName) -> Name {
    Name {
        prefix: q.prefix,
        local: q.local,
        uri: q.uri,
    }
}

fn bad(what: &str) -> NodeStoreError {
    NodeStoreError::BadEvents(what.to_owned())
}

/// `s` without spare capacity: the parser grows its strings as it reads,
/// and a document keeps millions of them until it is stored.
fn tight(mut s: String) -> String {
    s.shrink_to_fit();
    s
}

struct Open {
    label: OrdPath,
    next: i64,
}

/// A document turned into records, before its names are interned: each
/// element and attribute record holds the index of its name in `names`,
/// which lists every name once, in order of first use.
#[derive(Debug)]
pub(crate) struct Built {
    pub(crate) records: Vec<Record>,
    pub(crate) names: Vec<Name>,
}

impl Built {
    /// Replaces each name index with `ids[index]`, the name's dictionary
    /// ID.
    pub(crate) fn resolve(&mut self, ids: &[u32]) -> Result<()> {
        for r in &mut self.records {
            if let Body::Element { name, .. } | Body::Attribute { name, .. } = &mut r.body {
                *name = *ids
                    .get(*name as usize)
                    .ok_or_else(|| bad("name not interned"))?;
            }
        }
        Ok(())
    }
}

/// Builds a document's records from its events, one event at a time, so
/// the events need not all be in memory at once. Each event's strings
/// move into the records.
pub(crate) struct Builder {
    out: Vec<Record>,
    stack: Vec<Open>,
    pending: Vec<Segment>,
    names: Vec<Name>,
    ids: HashMap<Name, u32>,
    /// How many of `names` [`take`](Self::take) has handed out.
    handed: usize,
}

impl Builder {
    pub(crate) fn new() -> Self {
        Self {
            out: vec![Record {
                label: Some(OrdPath::root()),
                body: Body::Document,
            }],
            stack: vec![Open {
                label: OrdPath::root(),
                next: 1,
            }],
            pending: Vec::new(),
            names: Vec::new(),
            ids: HashMap::new(),
            handed: 0,
        }
    }

    /// How many records are finished and not taken yet.
    pub(crate) fn finished(&self) -> usize {
        self.out.len()
    }

    /// The records finished so far, and the names first used since the
    /// last take: a name's index is its position among every name handed
    /// out, in order. Records of an open element's text wait for its end.
    pub(crate) fn take(&mut self) -> Built {
        let names = self.names[self.handed..].to_vec();
        self.handed = self.names.len();
        Built {
            records: std::mem::take(&mut self.out),
            names,
        }
    }

    /// The index of `q` in the names seen so far, adding it if new.
    fn id(&mut self, q: QName) -> Result<u32> {
        let n = name_of(q);
        if let Some(&id) = self.ids.get(&n) {
            return Ok(id);
        }
        let id = u32::try_from(self.names.len()).map_err(|_| bad("too many names"))?;
        self.names.push(n.clone());
        self.ids.insert(n, id);
        Ok(id)
    }

    fn next_label(&mut self) -> Result<OrdPath> {
        let top = self.stack.last_mut().ok_or_else(|| bad("no open node"))?;
        let l = top.label.child(top.next);
        top.next = top
            .next
            .checked_add(2)
            .ok_or_else(|| bad("too many children"))?;
        Ok(l)
    }

    fn flush(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut segments = std::mem::take(&mut self.pending);
        // A pushed-to vector holds room for four segments; most text
        // nodes have one, and a large document has millions of them.
        segments.shrink_to_fit();
        let depth = self.stack.len() - 1;
        let has_chars = segments.iter().any(|s| !s.chars().is_empty());
        if has_chars && depth > 0 {
            let label = self.next_label()?;
            self.out.push(Record {
                label: Some(label),
                body: Body::Text(segments),
            });
        } else {
            self.out.push(Record {
                label: None,
                body: Body::Marker {
                    depth: u32::try_from(depth).map_err(|_| bad("too deep"))?,
                    segments,
                },
            });
        }
        Ok(())
    }

    /// Adds the next event.
    pub(crate) fn push(&mut self, e: Event) -> Result<()> {
        match e {
            Event::XmlDeclaration {
                version,
                encoding,
                standalone,
            } => self
                .pending
                .push(Segment::XmlDeclaration(Box::new(XmlDeclaration {
                    version,
                    encoding,
                    standalone,
                }))),
            Event::Doctype {
                name,
                public_id,
                system_id,
                internal_subset,
            } => self.pending.push(Segment::Doctype(Box::new(Doctype {
                name,
                public_id,
                system_id,
                internal_subset,
            }))),
            Event::Text(t) => self.pending.push(Segment::Text(tight(t))),
            Event::CData(t) => self.pending.push(Segment::CData(tight(t))),
            Event::StartEntity(n) => self.pending.push(Segment::StartEntity(n)),
            Event::EndEntity(n) => self.pending.push(Segment::EndEntity(n)),
            Event::SkippedEntity(n) => self.pending.push(Segment::SkippedEntity(n)),
            Event::StartElement(se) => {
                self.flush()?;
                let label = self.next_label()?;
                let name = self.id(se.name)?;
                self.out.push(Record {
                    label: Some(label.clone()),
                    body: Body::Element {
                        name,
                        namespaces: se
                            .namespaces
                            .into_iter()
                            .map(|n| (n.prefix, n.uri))
                            .collect(),
                        empty: se.empty,
                    },
                });
                let mut ord = 1i64;
                for a in se.attributes {
                    let name = self.id(a.name)?;
                    self.out.push(Record {
                        label: Some(label.child(ord)),
                        body: Body::Attribute {
                            name,
                            value: tight(a.value),
                            raw: a.raw.map(tight),
                            specified: a.specified,
                        },
                    });
                    ord += 2;
                }
                self.stack.push(Open { label, next: ord });
            }
            Event::EndElement(_) => {
                self.flush()?;
                if self.stack.len() < 2 {
                    return Err(bad("end tag without a start tag"));
                }
                self.stack.pop();
            }
            Event::Comment(c) => {
                self.flush()?;
                let label = self.next_label()?;
                self.out.push(Record {
                    label: Some(label),
                    body: Body::Comment(c),
                });
            }
            Event::ProcessingInstruction { target, data } => {
                self.flush()?;
                let label = self.next_label()?;
                self.out.push(Record {
                    label: Some(label),
                    body: Body::Pi { target, data },
                });
            }
        }
        Ok(())
    }

    /// The records not taken yet, once every event is in.
    pub(crate) fn finish(mut self) -> Result<Built> {
        self.flush()?;
        if self.stack.len() != 1 {
            return Err(bad("unclosed element"));
        }
        Ok(self.take())
    }
}

/// Builds the records of a document from a copy of its events.
pub(crate) fn build(events: &[Event]) -> Result<Built> {
    let mut b = Builder::new();
    for e in events {
        b.push(e.clone())?;
    }
    b.finish()
}

/// Parses `xml` (namespaces on, no external entities) into records, one
/// event at a time.
pub(crate) fn build_xml(xml: &[u8]) -> Result<Built> {
    let mut parser = Parser::new(xml, ParseOptions::default())?;
    let mut b = Builder::new();
    while let Some(e) = parser.next_event()? {
        b.push(e)?;
    }
    b.finish()
}

/// Gives the records of a new version of a document their labels (U-03).
/// `records` come from [`build`], whose fresh labels only give the tree's
/// shape here. `kept` has one entry per node after the document node, in
/// document order: the label the node keeps from the old version, or
/// `None` for a new node.
///
/// A kept node must be a child of its parent's label, after its kept
/// siblings; a new node's children are new as well. New nodes take
/// [`OrdPath::between`] labels stamped with `stamp` among kept siblings,
/// and fresh odd ordinals under a new parent, as at load time.
pub(crate) fn relabel(records: &mut [Record], kept: &[Option<OrdPath>], stamp: u64) -> Result<()> {
    // Record index of each node, its parent node and its children, read
    // from the fresh labels.
    let mut recs: Vec<usize> = Vec::new();
    let mut children: Vec<Vec<usize>> = Vec::new();
    let mut stack: Vec<(usize, &OrdPath)> = Vec::new();
    for (i, r) in records.iter().enumerate() {
        let Some(l) = &r.label else { continue };
        let n = recs.len();
        recs.push(i);
        children.push(Vec::new());
        while stack.last().is_some_and(|(_, p)| !p.is_parent_of(l)) {
            stack.pop();
        }
        if let Some(&(p, _)) = stack.last() {
            children[p].push(n);
        } else if n > 0 {
            return Err(bad("a node outside the document"));
        }
        stack.push((n, l));
    }
    if recs.len() != kept.len() + 1 {
        return Err(bad(&format!(
            "{} kept labels for {} nodes",
            kept.len(),
            recs.len().saturating_sub(1)
        )));
    }
    let keeps = |n: usize| {
        if n == 0 {
            Some(OrdPath::root())
        } else {
            kept[n - 1].clone()
        }
    };
    let mut labels: Vec<Option<OrdPath>> = vec![None; recs.len()];
    labels[0] = Some(OrdPath::root());
    let no_room = || bad("no room for a new label");
    for n in 0..recs.len() {
        let Some(parent) = labels[n].clone() else {
            return Err(bad("a node without a label"));
        };
        if keeps(n).is_none() {
            let mut ord = 1i64;
            for &c in &children[n] {
                if kept[c - 1].is_some() {
                    return Err(bad("a kept node inside a new one"));
                }
                labels[c] = Some(parent.child(ord));
                ord = ord.checked_add(2).ok_or_else(no_room)?;
            }
            continue;
        }
        let mut left: Option<OrdPath> = None;
        let mut run: Vec<usize> = Vec::new();
        let place = |run: &mut Vec<usize>,
                     left: Option<&OrdPath>,
                     right: Option<&OrdPath>,
                     labels: &mut [Option<OrdPath>]|
         -> Result<()> {
            if run.is_empty() {
                return Ok(());
            }
            let new = parent
                .between(left, right, stamp, run.len())
                .ok_or_else(no_room)?;
            for (&c, l) in run.iter().zip(new) {
                labels[c] = Some(l);
            }
            run.clear();
            Ok(())
        };
        for &c in &children[n] {
            match &kept[c - 1] {
                None => run.push(c),
                Some(k) => {
                    if !parent.is_parent_of(k) {
                        return Err(bad(&format!("kept label {k} is not a child of {parent}")));
                    }
                    if left.as_ref().is_some_and(|l| l >= k) {
                        return Err(bad(&format!("kept label {k} is out of order")));
                    }
                    place(&mut run, left.as_ref(), Some(k), &mut labels)?;
                    labels[c] = Some(k.clone());
                    left = Some(k.clone());
                }
            }
        }
        place(&mut run, left.as_ref(), None, &mut labels)?;
    }
    for (n, l) in labels.into_iter().enumerate() {
        records[recs[n]].label = l;
    }
    Ok(())
}
