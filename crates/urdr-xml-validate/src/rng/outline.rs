//! The outline of a RELAX NG schema ([`crate::outline`]): every element
//! pattern reachable from the start, by name.

use std::collections::HashSet;

use super::Schema;
use super::pattern::{Id, NameClass, Pat, Patterns};
use crate::outline::{Builder, Declared, Outline, OutlineName};

impl Schema {
    /// The schema's outline: for each element name, the children and
    /// attributes it may have and the values its text and attributes may
    /// take. Elements and attributes named by `anyName` or `nsName` are
    /// not listed; their parent allows any children or attributes.
    #[must_use]
    pub fn outline(&self) -> Outline {
        let p = self
            .patterns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut builder = Builder::default();
        let mut top = Declared::default();
        let mut queue = Vec::new();
        walk(
            &p,
            self.start,
            false,
            &mut top,
            &mut queue,
            &mut HashSet::new(),
        );
        for n in top.children {
            builder.top(n);
        }
        let mut done = HashSet::new();
        while let Some(e) = queue.pop() {
            if !done.insert(e) {
                continue;
            }
            let element = &p.elements[e as usize];
            let mut names = Vec::new();
            if !names_of(&p.name_classes[element.name as usize], &mut names) {
                continue;
            }
            let mut d = Declared::default();
            walk(
                &p,
                element.content,
                false,
                &mut d,
                &mut queue,
                &mut HashSet::new(),
            );
            for n in names {
                builder.add(
                    n,
                    Declared {
                        children: d.children.clone(),
                        any_children: d.any_children,
                        text: d.text,
                        text_values: d.text_values.clone(),
                        attributes: d.attributes.clone(),
                        any_attributes: d.any_attributes,
                    },
                );
            }
        }
        builder.finish()
    }
}

/// The names a name class lists; false if it allows names it cannot
/// list (`anyName`, `nsName`).
fn names_of(nc: &NameClass, out: &mut Vec<OutlineName>) -> bool {
    match nc {
        NameClass::Name(ns, local) => {
            out.push((ns.clone(), local.clone()));
            true
        }
        NameClass::Choice(a, b) => names_of(a, out) & names_of(b, out),
        NameClass::AnyName(_) | NameClass::NsName(..) => false,
    }
}

/// Adds what the content pattern `id` allows to `d`; `optional` is true
/// inside a part that may be left out.
fn walk(
    p: &Patterns,
    id: Id,
    optional: bool,
    d: &mut Declared,
    queue: &mut Vec<u32>,
    seen: &mut HashSet<(Id, bool)>,
) {
    if !seen.insert((id, optional)) {
        return;
    }
    match p.get(id) {
        Pat::NotAllowed | Pat::Empty | Pat::After(..) => {}
        Pat::Text => {
            d.text = true;
            d.text_values = None;
        }
        Pat::Choice(a, b) => {
            let optional = optional || p.nullable(a) || p.nullable(b);
            walk(p, a, optional, d, queue, seen);
            walk(p, b, optional, d, queue, seen);
        }
        Pat::Interleave(a, b) | Pat::Group(a, b) => {
            walk(p, a, optional, d, queue, seen);
            walk(p, b, optional, d, queue, seen);
        }
        Pat::OneOrMore(a) => walk(p, a, optional, d, queue, seen),
        Pat::List(_) | Pat::Data(_) | Pat::DataExcept(..) | Pat::Value(_) => {
            // Data as the content of an element: its text.
            let values = values_of(p, id);
            if d.text {
                if let (Some(list), Some(more)) = (&mut d.text_values, values) {
                    list.extend(more);
                } else {
                    d.text_values = None;
                }
            } else {
                d.text = true;
                d.text_values = values;
            }
        }
        Pat::Attribute(nc, value) => {
            let mut names = Vec::new();
            if !names_of(&p.name_classes[nc as usize], &mut names) {
                d.any_attributes = true;
            }
            let values = values_of(p, value);
            for n in names {
                d.attributes.push((n, !optional, values.clone()));
            }
        }
        Pat::Element(e) => {
            let mut names = Vec::new();
            if !names_of(
                &p.name_classes[p.elements[e as usize].name as usize],
                &mut names,
            ) {
                d.any_children = true;
            }
            d.children.extend(names);
            queue.push(e);
        }
    }
}

/// The values a data pattern lists; `None` if it allows others.
fn values_of(p: &Patterns, id: Id) -> Option<Vec<String>> {
    match p.get(id) {
        Pat::Value(v) => Some(vec![p.values[v as usize].text().to_owned()]),
        Pat::Choice(a, b) => {
            let mut v = values_of(p, a)?;
            v.extend(values_of(p, b)?);
            Some(v)
        }
        Pat::Empty => Some(vec![String::new()]),
        _ => None,
    }
}
