//! The outline of an XSD schema ([`crate::outline`]): every element
//! declaration reachable from the global ones, by name.

use std::collections::HashSet;

use super::components::{Content, ElementId, Particle, Schema, Term, TypeKind, TypeRef, Variety};
use crate::outline::{Builder, Declared, Outline, OutlineName};

/// How deep union member types are followed for their enumerations.
const UNION_DEPTH: usize = 8;

impl Schema {
    /// The schema's outline: for each element name, the children and
    /// attributes it may have and the values its text and attributes may
    /// take.
    #[must_use]
    pub fn outline(&self) -> Outline {
        let mut builder = Builder::default();
        let mut seen = HashSet::new();
        let mut queue: Vec<ElementId> = Vec::new();
        let mut globals: Vec<ElementId> = self.global_elements.values().copied().collect();
        globals.sort_by_key(|e| e.0);
        for id in globals {
            let decl = self.element_decl(id);
            if !decl.is_abstract {
                builder.top(name(&decl.name));
            }
            queue.push(id);
        }
        while let Some(id) = queue.pop() {
            if !seen.insert(id.0) {
                continue;
            }
            let decl = self.element_decl(id);
            let mut d = Declared::default();
            match decl.type_def {
                TypeRef::AnyType => {
                    d.any_children = true;
                    d.any_attributes = true;
                    d.text = true;
                }
                TypeRef::AnySimpleType | TypeRef::Builtin(_) => d.text = true,
                TypeRef::Defined(t) => match &self.type_def(t).kind {
                    TypeKind::Simple(_) => {
                        d.text = true;
                        d.text_values = self.enumeration(decl.type_def, 0);
                    }
                    TypeKind::Complex(c) => {
                        for u in &c.attributes {
                            let a = self.attribute_decl(u.declaration);
                            let values = match u.value.as_ref().or(a.value.as_ref()) {
                                Some(v) if v.fixed => Some(vec![v.lexical.clone()]),
                                _ => self.enumeration(a.type_def, 0),
                            };
                            d.attributes.push((name(&a.name), u.required, values));
                        }
                        d.any_attributes = c.attribute_wildcard.is_some();
                        match &c.content {
                            Content::Empty => {}
                            Content::Simple(tr) => {
                                d.text = true;
                                d.text_values = self.enumeration(*tr, 0);
                            }
                            Content::Elements { particle, mixed } => {
                                d.text = *mixed;
                                self.particle(particle, &mut d, &mut queue);
                            }
                            Content::Any => {
                                d.any_children = true;
                                d.text = true;
                            }
                        }
                        if c.open_content.is_some() {
                            d.any_children = true;
                        }
                    }
                },
            }
            builder.add(name(&decl.name), d);
        }
        builder.finish()
    }

    fn particle(&self, p: &Particle, d: &mut Declared, queue: &mut Vec<ElementId>) {
        if p.max == Some(0) {
            return;
        }
        match &p.term {
            Term::Element(id) => {
                for e in self.substitution_group(*id) {
                    d.children.push(name(&self.element_decl(e).name));
                    queue.push(e);
                }
            }
            Term::Sequence(ps) | Term::Choice(ps) | Term::All(ps) => {
                for p in ps {
                    self.particle(p, d, queue);
                }
            }
            Term::Any(_) => d.any_children = true,
        }
    }

    /// The values a simple type lists, as strings; `None` if it allows
    /// others too.
    fn enumeration(&self, t: TypeRef, depth: usize) -> Option<Vec<String>> {
        let TypeRef::Defined(id) = t else {
            return None;
        };
        let TypeKind::Simple(s) = &self.type_def(id).kind else {
            return None;
        };
        if let Some(values) = &s.facets.enumeration {
            return Some(
                values
                    .iter()
                    .map(|v| {
                        v.iter()
                            .map(urdr_xsd_types::to_string)
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect(),
            );
        }
        match &s.variety {
            Variety::Union(members) if depth < UNION_DEPTH => {
                let mut all = Vec::new();
                for m in members {
                    all.extend(self.enumeration(*m, depth + 1)?);
                }
                Some(all)
            }
            _ => None,
        }
    }
}

fn name(n: &(std::sync::Arc<str>, std::sync::Arc<str>)) -> OutlineName {
    (n.0.to_string(), n.1.to_string())
}
