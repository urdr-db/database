//! Content models as automata: matching children against them (SA-03)
//! and the constraints on them (SA-01): Element Declarations Consistent
//! and Unique Particle Attribution.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::components::{ElementId, Name, Particle, Schema, Term, TypeRef};
use super::error::{SchemaError, SchemaErrorKind};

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
    /// Moves that read one child with the declaration's name.
    /// Each with the particle it belongs to (its address in the schema,
    /// the same for every copy `minOccurs` and `maxOccurs` make).
    moves: Vec<Vec<(ElementId, usize, usize)>>,
    start: usize,
    accept: usize,
}

impl Nfa {
    pub(super) fn build(schema: &Schema, p: &Particle) -> Option<Nfa> {
        let mut nfa = Nfa {
            empty: Vec::new(),
            moves: Vec::new(),
            start: 0,
            accept: 0,
        };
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
                self.moves[s].push((*id, particle, e));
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

    /// Matches the children's names; `Err` with the index of the first
    /// child out of place (the number of children when more are needed).
    pub(super) fn run(&self, schema: &Schema, names: &[Name]) -> Result<(), usize> {
        let mut current = self.closure(vec![self.start]);
        for (i, name) in names.iter().enumerate() {
            let next: Vec<usize> = current
                .iter()
                .enumerate()
                .filter(|(_, on)| **on)
                .flat_map(|(s, _)| self.moves[s].iter())
                .filter(|(id, _, _)| schema.element_decl(*id).name == *name)
                .map(|(_, _, t)| *t)
                .collect();
            if next.is_empty() {
                return Err(i);
            }
            current = self.closure(next);
        }
        if current[self.accept] {
            Ok(())
        } else {
            Err(names.len())
        }
    }
}

/// Matches the children against an all group: each particle's element in
/// any order, as often as its occurrence range allows.
pub(super) fn all_group(
    schema: &Schema,
    group: &Particle,
    ps: &[Particle],
    names: &[Name],
) -> Result<(), usize> {
    if names.is_empty() && group.min == 0 {
        return Ok(());
    }
    if group.max == Some(0) {
        return Err(0);
    }
    let mut counts = vec![0u32; ps.len()];
    for (i, name) in names.iter().enumerate() {
        let k = ps.iter().enumerate().position(|(k, p)| {
            matches!(p.term, Term::Element(id) if schema.element_decl(id).name == *name)
                && p.max.is_none_or(|m| counts[k] < m)
        });
        match k {
            Some(k) => counts[k] += 1,
            None => return Err(i),
        }
    }
    if ps.iter().zip(&counts).all(|(p, c)| *c >= p.min) {
        Ok(())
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
        let start = set(vec![self.start]);
        let mut seen: HashSet<Vec<usize>> = HashSet::from([start.clone()]);
        let mut queue = vec![start];
        while let Some(states) = queue.pop() {
            let mut by_name: BTreeMap<&Name, (usize, Vec<usize>)> = BTreeMap::new();
            for &s in &states {
                for (id, particle, target) in &self.moves[s] {
                    let name = &schema.element_decl(*id).name;
                    let entry = by_name.entry(name).or_insert((*particle, Vec::new()));
                    if entry.0 != *particle {
                        return Some(name.clone());
                    }
                    entry.1.push(*target);
                }
            }
            for (_, (_, targets)) in by_name {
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
        }
    }
    let ambiguous = match &p.term {
        Term::All(ps) => {
            let mut names = BTreeSet::new();
            ps.iter().find_map(|q| match q.term {
                Term::Element(id) => {
                    let n = &schema.element_decl(id).name;
                    (!names.insert(n.clone())).then(|| n.clone())
                }
                _ => None,
            })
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
