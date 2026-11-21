//! Content models as automata: matching children against them (SA-03)
//! and the constraints on them (SA-01): Element Declarations Consistent
//! and Unique Particle Attribution.
//!
//! A child may match an element particle or a wildcard. As XSD 1.1 says
//! (§3.8.4.2), an element particle that matches takes precedence over a
//! wildcard that also does, so the two never compete.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use super::components::{ElementId, Name, Namespaces, Particle, Schema, Term, TypeRef, WildcardId};
use super::error::{SchemaError, SchemaErrorKind};

/// What a child matched: an element particle's declaration or a wildcard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Matched {
    Element(ElementId),
    Any(WildcardId),
}

/// The names of the element particles of a content model, for
/// `##definedSibling`.
fn siblings(schema: &Schema, p: &Particle, out: &mut HashSet<Name>) {
    match &p.term {
        Term::Element(id) => {
            out.insert(schema.element_decl(*id).name.clone());
        }
        Term::Sequence(ps) | Term::Choice(ps) | Term::All(ps) => {
            for p in ps {
                siblings(schema, p, out);
            }
        }
        Term::Any(_) => {}
    }
}

/// Whether a wildcard of a content model with these element names allows
/// `name`.
fn wildcard_allows(schema: &Schema, w: WildcardId, siblings: &HashSet<Name>, name: &Name) -> bool {
    let w = schema.wildcard(w);
    schema.wildcard_allows(w, name, true) && !(w.not_sibling && siblings.contains(name))
}

/// The most states a content model may expand to. `minOccurs` and
/// `maxOccurs` are expanded into copies of their term; a model that would
/// need more is reported unsupported until SA-01 compiles models into
/// automata with counters.
pub(super) const MAX_STATES: usize = 100_000;

/// A content model as a nondeterministic automaton (Thompson's
/// construction): matching keeps the set of states it can be in, so it
/// takes time in proportion to the children times the states, whatever
/// the model.
pub(super) struct Nfa {
    /// Moves that read nothing.
    empty: Vec<Vec<usize>>,
    /// Moves that read one child the declaration or wildcard matches.
    /// Each with the particle it belongs to (its address in the schema,
    /// the same for every copy `minOccurs` and `maxOccurs` make).
    moves: Vec<Vec<(Matched, usize, usize)>>,
    start: usize,
    accept: usize,
    /// The names of the model's element particles.
    siblings: HashSet<Name>,
}

impl Nfa {
    pub(super) fn build(schema: &Schema, p: &Particle) -> Option<Nfa> {
        let mut nfa = Nfa {
            empty: Vec::new(),
            moves: Vec::new(),
            start: 0,
            accept: 0,
            siblings: HashSet::new(),
        };
        siblings(schema, p, &mut nfa.siblings);
        let (start, accept) = nfa.particle(schema, p)?;
        nfa.start = start;
        nfa.accept = accept;
        Some(nfa)
    }

    fn state(&mut self) -> Option<usize> {
        if self.empty.len() >= MAX_STATES {
            return None;
        }
        self.empty.push(Vec::new());
        self.moves.push(Vec::new());
        Some(self.empty.len() - 1)
    }

    /// A fragment for a particle: its entry and exit states.
    fn particle(&mut self, schema: &Schema, p: &Particle) -> Option<(usize, usize)> {
        let start = self.state()?;
        let mut end = start;
        // The required copies, in a row.
        for _ in 0..p.min {
            let (s, e) = self.term(schema, p)?;
            self.empty[end].push(s);
            end = e;
        }
        match p.max {
            // Then one copy that repeats or is skipped.
            None => {
                let (s, e) = self.term(schema, p)?;
                let exit = self.state()?;
                self.empty[end].push(s);
                self.empty[end].push(exit);
                self.empty[e].push(s);
                self.empty[e].push(exit);
                end = exit;
            }
            // Then the optional copies, each of which may end the run.
            Some(max) => {
                let exit = self.state()?;
                for _ in p.min..max {
                    let (s, e) = self.term(schema, p)?;
                    self.empty[end].push(s);
                    self.empty[end].push(exit);
                    end = e;
                }
                self.empty[end].push(exit);
                end = exit;
            }
        }
        Some((start, end))
    }

    fn term(&mut self, schema: &Schema, p: &Particle) -> Option<(usize, usize)> {
        let particle = std::ptr::from_ref(p) as usize;
        match &p.term {
            Term::Element(id) => {
                let (s, e) = (self.state()?, self.state()?);
                self.moves[s].push((Matched::Element(*id), particle, e));
                Some((s, e))
            }
            Term::Any(w) => {
                let (s, e) = (self.state()?, self.state()?);
                self.moves[s].push((Matched::Any(*w), particle, e));
                Some((s, e))
            }
            Term::Sequence(ps) => {
                let start = self.state()?;
                let mut end = start;
                for p in ps {
                    let (s, e) = self.particle(schema, p)?;
                    self.empty[end].push(s);
                    end = e;
                }
                Some((start, end))
            }
            Term::Choice(ps) => {
                let (start, end) = (self.state()?, self.state()?);
                for p in ps {
                    let (s, e) = self.particle(schema, p)?;
                    self.empty[start].push(s);
                    self.empty[e].push(end);
                }
                Some((start, end))
            }
            // The reader allows an all group only as a whole content model.
            Term::All(_) => None,
        }
    }

    /// The states reachable from `states` without reading.
    fn closure(&self, states: Vec<usize>) -> Vec<bool> {
        let mut seen = vec![false; self.empty.len()];
        let mut stack = states;
        while let Some(s) = stack.pop() {
            if !std::mem::replace(&mut seen[s], true) {
                stack.extend(self.empty[s].iter().copied());
            }
        }
        seen
    }

    /// The moves from `states` that read `name`: those of element
    /// particles if any match, else those of wildcards. Each with its
    /// particle and target state.
    fn step<'a>(
        &'a self,
        schema: &Schema,
        states: impl Iterator<Item = usize>,
        name: &Name,
    ) -> Vec<&'a (Matched, usize, usize)> {
        let mut elements = Vec::new();
        let mut wildcards = Vec::new();
        for s in states {
            for m in &self.moves[s] {
                match m.0 {
                    Matched::Element(id) if schema.element_decl(id).name == *name => {
                        elements.push(m);
                    }
                    Matched::Any(w) if wildcard_allows(schema, w, &self.siblings, name) => {
                        wildcards.push(m);
                    }
                    _ => {}
                }
            }
        }
        if elements.is_empty() {
            wildcards
        } else {
            elements
        }
    }

    /// Matches the children's names, giving what each matched; `Err` with
    /// the index of the first child out of place (the number of children
    /// when more are needed).
    pub(super) fn run(&self, schema: &Schema, names: &[Name]) -> Result<Vec<Matched>, usize> {
        let mut current = self.closure(vec![self.start]);
        let mut matched = Vec::with_capacity(names.len());
        for (i, name) in names.iter().enumerate() {
            let on = current
                .iter()
                .enumerate()
                .filter(|(_, on)| **on)
                .map(|(s, _)| s);
            let moves = self.step(schema, on, name);
            let Some(first) = moves.first() else {
                return Err(i);
            };
            matched.push(first.0);
            current = self.closure(moves.iter().map(|m| m.2).collect());
        }
        if current[self.accept] {
            Ok(matched)
        } else {
            Err(names.len())
        }
    }
}

/// Matches the children against an all group: each particle's element in
/// any order, as often as its occurrence range allows; an element
/// particle before a wildcard.
pub(super) fn all_group(
    schema: &Schema,
    group: &Particle,
    ps: &[Particle],
    names: &[Name],
) -> Result<Vec<Matched>, usize> {
    if names.is_empty() && group.min == 0 {
        return Ok(Vec::new());
    }
    if group.max == Some(0) {
        return Err(0);
    }
    let mut sibling_names = HashSet::new();
    siblings(schema, group, &mut sibling_names);
    let mut counts = vec![0u32; ps.len()];
    let mut matched = Vec::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        let room = |k: usize, p: &Particle| p.max.is_none_or(|m| counts[k] < m);
        let element = ps.iter().enumerate().position(|(k, p)| {
            matches!(p.term, Term::Element(id) if schema.element_decl(id).name == *name)
                && room(k, p)
        });
        let k = element.or_else(|| {
            ps.iter().enumerate().position(|(k, p)| {
                matches!(p.term, Term::Any(w) if wildcard_allows(schema, w, &sibling_names, name))
                    && room(k, p)
            })
        });
        match k {
            Some(k) => {
                counts[k] += 1;
                matched.push(match ps[k].term {
                    Term::Element(id) => Matched::Element(id),
                    Term::Any(w) => Matched::Any(w),
                    _ => return Err(i),
                });
            }
            None => return Err(i),
        }
    }
    if ps.iter().zip(&counts).all(|(p, c)| *c >= p.min) {
        Ok(matched)
    } else {
        Err(names.len())
    }
}

/// The most sets of states the Unique Particle Attribution check explores;
/// a larger model is not checked.
const MAX_SUBSETS: usize = 10_000;

/// The most states a model may have for the Unique Particle Attribution
/// check; each set it explores costs time in proportion to them.
const MAX_CHECKED_STATES: usize = 5_000;

impl Nfa {
    /// Unique Particle Attribution (cos-nonambig): wherever matching can
    /// be, no child element may match two different particles. Explores
    /// the sets of states matching can be in; `Err` with the name two
    /// particles compete for. A model with more states than
    /// [`MAX_CHECKED_STATES`] or more state sets than [`MAX_SUBSETS`] is
    /// not checked yet (counters will make it cheap).
    fn ambiguous_name(&self, schema: &Schema) -> Option<Name> {
        if self.empty.len() > MAX_CHECKED_STATES {
            return None;
        }
        let set = |states: Vec<usize>| -> Vec<usize> {
            self.closure(states)
                .iter()
                .enumerate()
                .filter(|(_, on)| **on)
                .map(|(s, _)| s)
                .collect()
        };
        // Names that stand for every name a wildcard may match: one per
        // namespace that the model names, and one in no namespace it names.
        let mut others: Vec<Name> = Vec::new();
        let fresh: Arc<str> = Arc::from("\u{1}");
        let mut namespaces: BTreeSet<Arc<str>> =
            self.siblings.iter().map(|n| n.0.clone()).collect();
        namespaces.insert(Arc::from("\u{1}"));
        namespaces.insert(Arc::from(""));
        for ms in &self.moves {
            for (m, _, _) in ms {
                if let Matched::Any(w) = m
                    && let Namespaces::Only(l) | Namespaces::Not(l) =
                        &schema.wildcard(*w).namespaces
                {
                    namespaces.extend(l.iter().cloned());
                }
            }
        }
        for ns in namespaces {
            others.push((ns, fresh.clone()));
        }
        let start = set(vec![self.start]);
        let mut seen: HashSet<Vec<usize>> = HashSet::from([start.clone()]);
        let mut queue = vec![start];
        while let Some(states) = queue.pop() {
            let mut names: BTreeSet<&Name> = BTreeSet::new();
            let mut any = false;
            for &s in &states {
                for (m, _, _) in &self.moves[s] {
                    match m {
                        Matched::Element(id) => {
                            names.insert(&schema.element_decl(*id).name);
                        }
                        Matched::Any(_) => any = true,
                    }
                }
            }
            if any {
                names.extend(others.iter());
            }
            let mut by_name: BTreeMap<&Name, Vec<usize>> = BTreeMap::new();
            for name in names {
                let moves = self.step(schema, states.iter().copied(), name);
                if let Some(first) = moves.first()
                    && moves.iter().any(|m| m.1 != first.1)
                {
                    return Some(name.clone());
                }
                if !moves.is_empty() {
                    by_name.insert(name, moves.iter().map(|m| m.2).collect());
                }
            }
            for (_, targets) in by_name {
                let next = set(targets);
                if seen.len() >= MAX_SUBSETS {
                    return None;
                }
                if seen.insert(next.clone()) {
                    queue.push(next);
                }
            }
        }
        None
    }
}

/// Checks the constraints on a complex type's content model: Element
/// Declarations Consistent and Unique Particle Attribution.
pub(super) fn check_model(schema: &Schema, p: &Particle) -> Result<(), SchemaError> {
    let invalid = |c: &'static str, m: String| SchemaError::new(SchemaErrorKind::Invalid(c), m);
    let show = |n: &Name| {
        if n.0.is_empty() {
            n.1.to_string()
        } else {
            format!("Q{{{}}}{}", n.0, n.1)
        }
    };
    let mut types: HashMap<Name, TypeRef> = HashMap::new();
    let mut stack = vec![p];
    while let Some(p) = stack.pop() {
        match &p.term {
            Term::Element(id) => {
                let d = schema.element_decl(*id);
                if let Some(t) = types.insert(d.name.clone(), d.type_def)
                    && t != d.type_def
                {
                    return Err(invalid(
                        "cos-element-consistent",
                        format!(
                            "two declarations of {} in one content model have different types",
                            show(&d.name)
                        ),
                    ));
                }
            }
            Term::Sequence(ps) | Term::Choice(ps) | Term::All(ps) => stack.extend(ps),
            Term::Any(_) => {}
        }
    }
    let ambiguous = match &p.term {
        Term::All(ps) => {
            let mut names = BTreeSet::new();
            let wildcards: Vec<WildcardId> = ps
                .iter()
                .filter_map(|q| match q.term {
                    Term::Any(w) => Some(w),
                    _ => None,
                })
                .collect();
            let overlap = wildcards.iter().enumerate().any(|(i, a)| {
                wildcards[i + 1..]
                    .iter()
                    .any(|b| schema.wildcard(*a).overlaps(schema.wildcard(*b)))
            });
            if overlap {
                Some((Arc::from(""), Arc::from("*")))
            } else {
                ps.iter().find_map(|q| match q.term {
                    Term::Element(id) => {
                        let n = &schema.element_decl(id).name;
                        (!names.insert(n.clone())).then(|| n.clone())
                    }
                    _ => None,
                })
            }
        }
        _ => Nfa::build(schema, p).and_then(|nfa| nfa.ambiguous_name(schema)),
    };
    match ambiguous {
        Some(n) => Err(invalid(
            "cos-nonambig",
            format!("{} can match two particles of one content model", show(&n)),
        )),
        None => Ok(()),
    }
}
