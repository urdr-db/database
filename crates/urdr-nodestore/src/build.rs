//! Turns parser events into records with ORDPATH labels.

use std::collections::HashMap;

use urdr_xml_parse::{Event, QName};

use crate::error::{NodeStoreError, Result};
use crate::names::Name;
use crate::ordpath::OrdPath;
use crate::record::{Body, Record, Segment};

pub(crate) fn name_of(q: &QName) -> Name {
    Name {
        prefix: q.prefix.clone(),
        local: q.local.clone(),
        uri: q.uri.clone(),
    }
}

/// Every element and attribute name in `events`, once each.
pub(crate) fn names_in(events: &[Event]) -> Vec<Name> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for e in events {
        if let Event::StartElement(se) = e {
            for q in std::iter::once(&se.name).chain(se.attributes.iter().map(|a| &a.name)) {
                let n = name_of(q);
                if seen.insert(n.clone()) {
                    out.push(n);
                }
            }
        }
    }
    out
}

fn bad(what: &str) -> NodeStoreError {
    NodeStoreError::BadEvents(what.to_owned())
}

struct Open {
    label: OrdPath,
    next: i64,
}

/// Builds the records of a document from its events. `ids` maps every
/// name in the events to its dictionary ID.
pub(crate) fn build(events: &[Event], ids: &HashMap<Name, u32>) -> Result<Vec<Record>> {
    let mut out = vec![Record {
        label: Some(OrdPath::root()),
        body: Body::Document,
    }];
    let mut stack = vec![Open {
        label: OrdPath::root(),
        next: 1,
    }];
    let mut pending: Vec<Segment> = Vec::new();
    let id = |q: &QName| {
        ids.get(&name_of(q))
            .copied()
            .ok_or_else(|| bad("name not interned"))
    };

    fn next_label(stack: &mut [Open]) -> Result<OrdPath> {
        let top = stack.last_mut().ok_or_else(|| bad("no open node"))?;
        let l = top.label.child(top.next);
        top.next = top
            .next
            .checked_add(2)
            .ok_or_else(|| bad("too many children"))?;
        Ok(l)
    }

    fn flush(stack: &mut [Open], pending: &mut Vec<Segment>, out: &mut Vec<Record>) -> Result<()> {
        if pending.is_empty() {
            return Ok(());
        }
        let segments = std::mem::take(pending);
        let depth = stack.len() - 1;
        let has_chars = segments.iter().any(|s| !s.chars().is_empty());
        if has_chars && depth > 0 {
            let label = next_label(stack)?;
            out.push(Record {
                label: Some(label),
                body: Body::Text(segments),
            });
        } else {
            out.push(Record {
                label: None,
                body: Body::Marker {
                    depth: u32::try_from(depth).map_err(|_| bad("too deep"))?,
                    segments,
                },
            });
        }
        Ok(())
    }

    for e in events {
        match e {
            Event::XmlDeclaration {
                version,
                encoding,
                standalone,
            } => pending.push(Segment::XmlDeclaration {
                version: version.clone(),
                encoding: encoding.clone(),
                standalone: *standalone,
            }),
            Event::Doctype {
                name,
                public_id,
                system_id,
                internal_subset,
            } => pending.push(Segment::Doctype {
                name: name.clone(),
                public_id: public_id.clone(),
                system_id: system_id.clone(),
                internal_subset: internal_subset.clone(),
            }),
            Event::Text(t) => pending.push(Segment::Text(t.clone())),
            Event::CData(t) => pending.push(Segment::CData(t.clone())),
            Event::StartEntity(n) => pending.push(Segment::StartEntity(n.clone())),
            Event::EndEntity(n) => pending.push(Segment::EndEntity(n.clone())),
            Event::SkippedEntity(n) => pending.push(Segment::SkippedEntity(n.clone())),
            Event::StartElement(se) => {
                flush(&mut stack, &mut pending, &mut out)?;
                let label = next_label(&mut stack)?;
                out.push(Record {
                    label: Some(label.clone()),
                    body: Body::Element {
                        name: id(&se.name)?,
                        namespaces: se
                            .namespaces
                            .iter()
                            .map(|n| (n.prefix.clone(), n.uri.clone()))
                            .collect(),
                        empty: se.empty,
                    },
                });
                let mut ord = 1i64;
                for a in &se.attributes {
                    out.push(Record {
                        label: Some(label.child(ord)),
                        body: Body::Attribute {
                            name: id(&a.name)?,
                            value: a.value.clone(),
                            raw: a.raw.clone(),
                            specified: a.specified,
                        },
                    });
                    ord += 2;
                }
                stack.push(Open { label, next: ord });
            }
            Event::EndElement(_) => {
                flush(&mut stack, &mut pending, &mut out)?;
                if stack.len() < 2 {
                    return Err(bad("end tag without a start tag"));
                }
                stack.pop();
            }
            Event::Comment(c) => {
                flush(&mut stack, &mut pending, &mut out)?;
                let label = next_label(&mut stack)?;
                out.push(Record {
                    label: Some(label),
                    body: Body::Comment(c.clone()),
                });
            }
            Event::ProcessingInstruction { target, data } => {
                flush(&mut stack, &mut pending, &mut out)?;
                let label = next_label(&mut stack)?;
                out.push(Record {
                    label: Some(label),
                    body: Body::Pi {
                        target: target.clone(),
                        data: data.clone(),
                    },
                });
            }
        }
    }
    flush(&mut stack, &mut pending, &mut out)?;
    if stack.len() != 1 {
        return Err(bad("unclosed element"));
    }
    Ok(out)
}
