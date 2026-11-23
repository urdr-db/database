//! Content models as automata: matching children against them (SA-03)
//! and the constraints on them (SA-01): Element Declarations Consistent
//! and Unique Particle Attribution.
//!
//! A child may match an element particle or a wildcard. As XSD 1.1 says
//! (§3.8.4.2), an element particle that matches takes precedence over a
//! wildcard that also does, so the two never compete.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use super::components::{
    ElementId, Name, Namespaces, OpenContent, Particle, Process, Schema, Term, WildcardId,
    same_type_tables,
};
use super::error::{SchemaError, SchemaErrorKind};
use super::read::same_values;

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
        // With the elements substitutable for it (§3.10.1).
        Term::Element(id) => {
            for e in schema.substitution_group(*id) {
                out.insert(schema.element_decl(e).name.clone());
            }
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
    fn step(
        &self,
        schema: &Schema,
        states: impl Iterator<Item = usize>,
        name: &Name,
    ) -> Vec<(Matched, usize, usize)> {
        self.step_in(schema, states, name, false)
    }

    /// [`Nfa::step`], with element particles matching every member of
    /// their substitution groups when `whole`, as the constraints on
    /// schemas count them.
    fn step_in(
        &self,
        schema: &Schema,
        states: impl Iterator<Item = usize>,
        name: &Name,
        whole: bool,
    ) -> Vec<(Matched, usize, usize)> {
        let mut elements = Vec::new();
        let mut wildcards = Vec::new();
        for s in states {
            for m in &self.moves[s] {
                match m.0 {
                    Matched::Element(id) => {
                        let d = if whole {
                            schema.in_group(id, name)
                        } else {
                            schema.substitute(id, name)
                        };
                        if let Some(d) = d {
                            elements.push((Matched::Element(d), m.1, m.2));
                        }
                    }
                    Matched::Any(w) if wildcard_allows(schema, w, &self.siblings, name) => {
                        wildcards.push(*m);
                    }
                    Matched::Any(_) => {}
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
    pub(super) fn run(
        &self,
        schema: &Schema,
        names: &[Name],
        open: Option<OpenContent>,
    ) -> Result<Vec<Matched>, Mismatch> {
        let mut current = self.closure(vec![self.start]);
        let mut matched = Vec::with_capacity(names.len());
        // In suffix mode, once a child is open content, so are the rest.
        let mut in_suffix = false;
        for (i, name) in names.iter().enumerate() {
            let on = current
                .iter()
                .enumerate()
                .filter(|(_, on)| **on)
                .map(|(s, _)| s);
            let moves = if in_suffix {
                Vec::new()
            } else {
                self.step(schema, on, name)
            };
            let Some(first) = moves.first() else {
                // A child the model cannot take may be open content.
                match open {
                    Some(o)
                        if wildcard_allows(schema, o.wildcard, &self.siblings, name)
                            && (o.interleave || current[self.accept]) =>
                    {
                        in_suffix = !o.interleave;
                        matched.push(Matched::Any(o.wildcard));
                        continue;
                    }
                    _ => return Err(Mismatch { at: i, matched }),
                }
            };
            matched.push(first.0);
            current = self.closure(moves.iter().map(|m| m.2).collect());
        }
        if current[self.accept] {
            Ok(matched)
        } else {
            Err(Mismatch {
                at: names.len(),
                matched,
            })
        }
    }
}

/// Where children stopped fitting a content model: the first child the
/// model cannot take (`at`, the number of children when the model wanted
/// more), and what the children before it matched.
pub(super) struct Mismatch {
    pub at: usize,
    pub matched: Vec<Matched>,
}

/// Matches the children against an all group: each particle's element in
/// any order, as often as its occurrence range allows; an element
/// particle before a wildcard.
pub(super) fn all_group(
    schema: &Schema,
    group: &Particle,
    ps: &[Particle],
    names: &[Name],
    open: Option<OpenContent>,
) -> Result<Vec<Matched>, Mismatch> {
    if names.is_empty() && group.min == 0 {
        return Ok(Vec::new());
    }
    if group.max == Some(0) {
        return Err(Mismatch {
            at: 0,
            matched: Vec::new(),
        });
    }
    let mut sibling_names = HashSet::new();
    siblings(schema, group, &mut sibling_names);
    let mut counts = vec![0u32; ps.len()];
    let mut matched = Vec::with_capacity(names.len());
    let mut in_suffix = false;
    let complete = |counts: &[u32]| {
        ps.iter().zip(counts).all(|(p, c)| *c >= p.min)
            || (group.min == 0 && counts.iter().all(|c| *c == 0))
    };
    for (i, name) in names.iter().enumerate() {
        let room = |k: usize, p: &Particle| !in_suffix && p.max.is_none_or(|m| counts[k] < m);
        let element = ps.iter().enumerate().position(|(k, p)| {
            matches!(p.term, Term::Element(id) if schema.substitute(id, name).is_some())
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
                    Term::Element(id) => match schema.substitute(id, name) {
                        Some(d) => Matched::Element(d),
                        None => return Err(Mismatch { at: i, matched }),
                    },
                    Term::Any(w) => Matched::Any(w),
                    _ => return Err(Mismatch { at: i, matched }),
                });
            }
            None => match open {
                Some(o)
                    if wildcard_allows(schema, o.wildcard, &sibling_names, name)
                        && (o.interleave || complete(&counts)) =>
                {
                    in_suffix = !o.interleave;
                    matched.push(Matched::Any(o.wildcard));
                }
                _ => return Err(Mismatch { at: i, matched }),
            },
        }
    }
    if complete(&counts) {
        Ok(matched)
    } else {
        Err(Mismatch {
            at: names.len(),
            matched,
        })
    }
}

/// The most sets of states the Unique Particle Attribution check explores;
/// a larger model is not checked.
const MAX_SUBSETS: usize = 10_000;

/// The most states a model may have for the Unique Particle Attribution
/// check; each set it explores costs time in proportion to them.
const MAX_CHECKED_STATES: usize = 5_000;

impl Nfa {
    /// Names that stand for every name a wildcard of the model may match:
    /// one per namespace that the model names, and one in no namespace it
    /// names. Their local name is not an XML name, so no element particle
    /// matches them.
    fn wildcard_names(&self, schema: &Schema) -> Vec<Name> {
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
        namespaces
            .into_iter()
            .map(|ns| (ns, fresh.clone()))
            .collect()
    }

    /// The states reachable from `states` without reading, in order.
    fn closed_set(&self, states: Vec<usize>) -> Vec<usize> {
        self.closure(states)
            .iter()
            .enumerate()
            .filter(|(_, on)| **on)
            .map(|(s, _)| s)
            .collect()
    }

    /// Unique Particle Attribution (cos-nonambig): wherever matching can
    /// be, no child element may match two different particles. Explores
    /// the sets of states matching can be in (the subset construction of
    /// a deterministic automaton); `Err` with the name two particles
    /// compete for. A model with more states than [`MAX_CHECKED_STATES`]
    /// or more state sets than [`MAX_SUBSETS`] is not checked yet
    /// (counters will make it cheap).
    ///
    /// Each set is read once: every move of its states is filed under the
    /// names it reads (each member of an element particle's substitution
    /// group), so a set costs time in proportion to its moves and their
    /// groups, not to its names times its moves. An element particle that
    /// reads a name takes precedence over a wildcard, so wildcards only
    /// count for the names in [`Nfa::wildcard_names`].
    fn ambiguous_name(&self, schema: &Schema) -> Option<Name> {
        if self.empty.len() > MAX_CHECKED_STATES {
            return None;
        }
        let others = self.wildcard_names(schema);
        let start = self.closed_set(vec![self.start]);
        let mut seen: HashSet<Vec<usize>> = HashSet::from([start.clone()]);
        let mut queue = vec![start];
        // The sets of states moves have led to, before their closure.
        let mut reached: HashSet<Vec<usize>> = HashSet::new();
        // The closure of each state a move leads to.
        let mut closures: HashMap<usize, Vec<usize>> = HashMap::new();
        while let Some(states) = queue.pop() {
            // For each name: the particles that read it and where they go.
            let mut by_name: BTreeMap<&Name, Vec<(usize, usize)>> = BTreeMap::new();
            let mut wildcards: Vec<(WildcardId, usize, usize)> = Vec::new();
            for &s in &states {
                for &(m, particle, target) in &self.moves[s] {
                    match m {
                        Matched::Element(id) => match schema.groups.get(&id) {
                            Some(members) => {
                                for name in members.keys() {
                                    by_name.entry(name).or_default().push((particle, target));
                                }
                            }
                            None => by_name
                                .entry(&schema.element_decl(id).name)
                                .or_default()
                                .push((particle, target)),
                        },
                        Matched::Any(w) => wildcards.push((w, particle, target)),
                    }
                }
            }
            if !wildcards.is_empty() {
                for name in &others {
                    if by_name.contains_key(name) {
                        continue;
                    }
                    let moves: Vec<(usize, usize)> = wildcards
                        .iter()
                        .filter(|(w, _, _)| wildcard_allows(schema, *w, &self.siblings, name))
                        .map(|&(_, particle, target)| (particle, target))
                        .collect();
                    if !moves.is_empty() {
                        by_name.insert(name, moves);
                    }
                }
            }
            for (name, moves) in &by_name {
                if moves.iter().any(|m| m.0 != moves[0].0) {
                    return Some((*name).clone());
                }
            }
            for (_, moves) in by_name {
                if seen.len() >= MAX_SUBSETS {
                    return None;
                }
                let mut targets: Vec<usize> = moves.into_iter().map(|m| m.1).collect();
                targets.sort_unstable();
                targets.dedup();
                // Most names of a set lead to states met before, whose
                // closure is known to have been seen.
                if !reached.insert(targets.clone()) {
                    continue;
                }
                let next = match targets[..] {
                    [one] => closures
                        .entry(one)
                        .or_insert_with(|| self.closed_set(vec![one]))
                        .clone(),
                    _ => self.closed_set(targets),
                };
                if seen.insert(next.clone()) {
                    queue.push(next);
                }
            }
        }
        None
    }
}

#[cfg(test)]
impl Nfa {
    /// The Unique Particle Attribution check as first written, kept as a
    /// reference for [`Nfa::ambiguous_name`]: it asks, for each name, every
    /// state of a set for its moves, so it takes time in proportion to the
    /// names times the moves of each set. The tests compare the two.
    ///
    /// Unique Particle Attribution (cos-nonambig): wherever matching can
    /// be, no child element may match two different particles. Explores
    /// the sets of states matching can be in; `Err` with the name two
    /// particles compete for. A model with more states than
    /// [`MAX_CHECKED_STATES`] or more state sets than [`MAX_SUBSETS`] is
    /// not checked yet (counters will make it cheap).
    fn ambiguous_name_reference(&self, schema: &Schema) -> Option<Name> {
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
                            for d in schema.whole_group(*id) {
                                names.insert(&schema.element_decl(d).name);
                            }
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
                let moves = self.step_in(schema, states.iter().copied(), name, true);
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
    let mut types: HashMap<Name, ElementId> = HashMap::new();
    let mut wildcards: Vec<WildcardId> = Vec::new();
    let mut stack = vec![p];
    while let Some(p) = stack.pop() {
        match &p.term {
            Term::Element(id) => {
                for e in schema.whole_group(*id) {
                    let d = schema.element_decl(e);
                    if let Some(o) = types.insert(d.name.clone(), e)
                        && (schema.element_decl(o).type_def != d.type_def
                            || !same_type_tables(
                                &schema.element_decl(o).alternatives,
                                &d.alternatives,
                            ))
                    {
                        return Err(invalid(
                            "cos-element-consistent",
                            format!(
                                "two declarations of {} in one content model have different types or type tables",
                                show(&d.name)
                            ),
                        ));
                    }
                }
            }
            Term::Sequence(ps) | Term::Choice(ps) | Term::All(ps) => stack.extend(ps),
            Term::Any(w) => wildcards.push(*w),
        }
    }
    // A strict or lax wildcard that takes a name with a global declaration
    // takes that declaration, whose type table must be that of a
    // like-named element particle of the model (cos-element-consistent.3).
    // Their types are compared when an element is validated, since an
    // xsi:type may reconcile them.
    for w in wildcards {
        let w = schema.wildcard(w);
        if w.process == Process::Skip || w.not_sibling {
            continue;
        }
        for (name, e) in &types {
            let Some(g) = schema.global_elements.get(name) else {
                continue;
            };
            let (d, g) = (schema.element_decl(*e), schema.element_decl(*g));
            if schema.wildcard_allows(w, name, true)
                && !same_type_tables(&d.alternatives, &g.alternatives)
            {
                return Err(invalid(
                    "cos-element-consistent",
                    format!(
                        "a wildcard takes the global declaration of {}, whose type table differs from the element particle's",
                        show(name)
                    ),
                ));
            }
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
                    Term::Element(id) => schema.whole_group(id).into_iter().find_map(|e| {
                        let n = &schema.element_decl(e).name;
                        (!names.insert(n.clone())).then(|| n.clone())
                    }),
                    _ => None,
                })
            }
        }
        _ => Nfa::build(schema, p).and_then(|nfa| {
            let found = nfa.ambiguous_name(schema);
            #[cfg(test)]
            tests::compare(nfa.ambiguous_name_reference(schema), &found);
            found
        }),
    };
    match ambiguous {
        Some(n) => Err(invalid(
            "cos-nonambig",
            format!("{} can match two particles of one content model", show(&n)),
        )),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;

/// Whether a content model restricts another.
pub(super) enum Restricts {
    Yes,
    /// It does not, and why.
    No(String),
    /// Not checked: too large, or a kind of model not checked yet.
    Unchecked,
}

/// Content Type Restricts (§3.4.6.4): every sequence of children the
/// restriction `r` allows, the base `b` allows too, and each child an
/// element particle of `r` matches is matched in `b` by an element
/// particle whose declaration it restricts or by a wildcard. Explores the
/// pairs of states matching both can be in.
pub(super) fn restricts(schema: &Schema, r: &Particle, b: &Particle) -> Restricts {
    restricts_open(schema, r, None, b, None)
}

/// [`restricts`], for content models with open content: an element the
/// model does not take may be the open content's. Suffix mode is checked
/// as if interleaved.
pub(super) fn restricts_open(
    schema: &Schema,
    r: &Particle,
    r_open: Option<OpenContent>,
    b: &Particle,
    b_open: Option<OpenContent>,
) -> Restricts {
    let (Some(rm), Some(bm)) = (Machine::new(schema, r), Machine::new(schema, b)) else {
        return Restricts::Unchecked;
    };
    rm.restricts(schema, r_open, &bm, b_open)
}

fn show(n: &Name) -> String {
    if n.0.is_empty() {
        n.1.to_string()
    } else {
        format!("Q{{{}}}{}", n.0, n.1)
    }
}

/// Whether what a child matched in the restriction restricts what it
/// matched in the base.
fn particle_restricts(schema: &Schema, r: Matched, b: Matched) -> Result<(), String> {
    match (r, b) {
        (Matched::Element(r), Matched::Element(b)) if r == b => Ok(()),
        (Matched::Element(r), Matched::Element(b)) => {
            let (rd, bd) = (schema.element_decl(r), schema.element_decl(b));
            let name = show(&rd.name);
            if rd.nillable && !bd.nillable {
                return Err(format!("{name} is nillable, but not in the base type"));
            }
            if let Some(bv) = &bd.value
                && bv.fixed
                && !rd
                    .value
                    .as_ref()
                    .is_some_and(|v| v.fixed && same_values(&v.values, &bv.values))
            {
                return Err(format!("{name} must keep the base type's fixed value"));
            }
            if !bd.block.iter().all(|b| rd.block.contains(b)) {
                return Err(format!(
                    "{name} must block at least the substitutions it blocks in the base type"
                ));
            }
            if !schema.derives(rd.type_def, bd.type_def, false) {
                return Err(format!(
                    "the type of {name} is not derived by restriction from its type in the base type"
                ));
            }
            Ok(())
        }
        (Matched::Element(_), Matched::Any(_)) => Ok(()),
        (Matched::Any(_), Matched::Element(b)) => Err(format!(
            "a wildcard cannot restrict the element {}",
            show(&schema.element_decl(b).name)
        )),
        (Matched::Any(r), Matched::Any(b)) => {
            if schema.wildcard(r).as_strict_as(schema.wildcard(b)) {
                Ok(())
            } else {
                Err("a wildcard's processContents is weaker than the base type's".to_owned())
            }
        }
    }
}

/// A content model to match children against, one at a time: an
/// automaton, or an all group, whose state is how often each of its
/// particles has matched.
enum Machine<'a> {
    Nfa(Nfa, Vec<bool>),
    All {
        group: &'a Particle,
        particles: &'a [Particle],
        siblings: HashSet<Name>,
    },
}

impl<'a> Machine<'a> {
    fn new(schema: &Schema, p: &'a Particle) -> Option<Machine<'a>> {
        match &p.term {
            Term::All(ps) => {
                if ps
                    .iter()
                    .any(|q| !matches!(q.term, Term::Element(_) | Term::Any(_)))
                {
                    return None;
                }
                let mut names = HashSet::new();
                siblings(schema, p, &mut names);
                Some(Machine::All {
                    group: p,
                    particles: ps,
                    siblings: names,
                })
            }
            _ => {
                let nfa = Nfa::build(schema, p)?;
                if nfa.empty.len() > MAX_CHECKED_STATES {
                    return None;
                }
                let live = nfa.live();
                Some(Machine::Nfa(nfa, live))
            }
        }
    }

    fn siblings(&self) -> &HashSet<Name> {
        match self {
            Machine::Nfa(n, _) => &n.siblings,
            Machine::All { siblings, .. } => siblings,
        }
    }

    /// The names of the members of substitution groups of the model's
    /// element particles.
    fn members(&self, schema: &Schema) -> Vec<Name> {
        let ids: Vec<ElementId> = match self {
            Machine::Nfa(n, _) => n
                .moves
                .iter()
                .flatten()
                .filter_map(|(m, _, _)| match m {
                    Matched::Element(e) => Some(*e),
                    Matched::Any(_) => None,
                })
                .collect(),
            Machine::All { particles, .. } => particles
                .iter()
                .filter_map(|q| match q.term {
                    Term::Element(e) => Some(e),
                    _ => None,
                })
                .collect(),
        };
        ids.into_iter()
            .flat_map(|e| schema.substitution_group(e))
            .map(|e| schema.element_decl(e).name.clone())
            .collect()
    }

    /// The wildcards of the model.
    fn wildcards(&self) -> Vec<WildcardId> {
        match self {
            Machine::Nfa(n, _) => n
                .moves
                .iter()
                .flatten()
                .filter_map(|(m, _, _)| match m {
                    Matched::Any(w) => Some(*w),
                    Matched::Element(_) => None,
                })
                .collect(),
            Machine::All { particles, .. } => particles
                .iter()
                .filter_map(|q| match q.term {
                    Term::Any(w) => Some(w),
                    _ => None,
                })
                .collect(),
        }
    }

    fn start(&self) -> Vec<usize> {
        match self {
            Machine::Nfa(n, _) => n.set(vec![n.start]),
            Machine::All { particles, .. } => vec![0; particles.len()],
        }
    }

    fn accepts(&self, state: &[usize]) -> bool {
        match self {
            Machine::Nfa(n, _) => state.contains(&n.accept),
            Machine::All {
                group, particles, ..
            } => {
                (group.min == 0 && state.iter().all(|c| *c == 0))
                    || (group.max != Some(0)
                        && particles
                            .iter()
                            .zip(state)
                            .all(|(p, c)| *c >= p.min as usize))
            }
        }
    }

    /// Whether matching can still end from `state`.
    fn live(&self, state: &[usize]) -> bool {
        match self {
            Machine::Nfa(_, live) => state.iter().any(|s| live[*s]),
            Machine::All { .. } => true,
        }
    }

    /// What a child named `name` matches from `state`, and the state after.
    fn step(&self, schema: &Schema, state: &[usize], name: &Name) -> Option<(Matched, Vec<usize>)> {
        match self {
            Machine::Nfa(n, _) => {
                let moves = n.step(schema, state.iter().copied(), name);
                let first = moves.first()?.0;
                Some((first, n.set(moves.iter().map(|m| m.2).collect())))
            }
            Machine::All {
                group,
                particles,
                siblings,
            } => {
                if group.max == Some(0) {
                    return None;
                }
                let room = |k: usize, p: &Particle| p.max.is_none_or(|m| state[k] < m as usize);
                let k = particles
                    .iter()
                    .enumerate()
                    .position(|(k, p)| {
                        matches!(p.term, Term::Element(id) if schema.substitute(id, name).is_some())
                            && room(k, p)
                    })
                    .or_else(|| {
                        particles.iter().enumerate().position(|(k, p)| {
                            matches!(p.term, Term::Any(w) if wildcard_allows(schema, w, siblings, name))
                                && room(k, p)
                        })
                    })?;
                let p = &particles[k];
                let mut next = state.to_vec();
                // Beyond its minimum, an unbounded particle's count no
                // longer matters.
                let cap = p.max.unwrap_or(p.min).max(1) as usize;
                next[k] = (next[k] + 1).min(cap);
                let matched = match p.term {
                    Term::Element(id) => Matched::Element(schema.substitute(id, name)?),
                    Term::Any(w) => Matched::Any(w),
                    _ => return None,
                };
                Some((matched, next))
            }
        }
    }

    /// [`Machine::step`], falling back on open content; `suffix` is
    /// whether suffix open content has begun, after which only it may
    /// match.
    fn step_open(
        &self,
        schema: &Schema,
        (state, suffix): &(Vec<usize>, bool),
        name: &Name,
        open: Option<OpenContent>,
    ) -> Option<(Matched, (Vec<usize>, bool))> {
        if !suffix && let Some((m, next)) = self.step(schema, state, name) {
            return Some((m, (next, false)));
        }
        let o = open?;
        (wildcard_allows(schema, o.wildcard, self.siblings(), name)
            && (o.interleave || self.accepts(state)))
        .then(|| (Matched::Any(o.wildcard), (state.clone(), !o.interleave)))
    }

    /// Whether this model restricts `base`: see [`restricts`].
    fn restricts(
        &self,
        schema: &Schema,
        open: Option<OpenContent>,
        base: &Machine,
        base_open: Option<OpenContent>,
    ) -> Restricts {
        // Names that stand for every name: those either model names, the
        // names their wildcards leave out, and one fresh name per
        // namespace they name and for every other.
        let mut names: BTreeSet<Name> = self.siblings().union(base.siblings()).cloned().collect();
        names.extend(self.members(schema));
        names.extend(base.members(schema));
        let mut namespaces: BTreeSet<Arc<str>> = names.iter().map(|n| n.0.clone()).collect();
        namespaces.insert(Arc::from("\u{1}"));
        namespaces.insert(Arc::from(""));
        let mut defined = false;
        let opens = open.into_iter().chain(base_open).map(|o| o.wildcard);
        for w in self
            .wildcards()
            .into_iter()
            .chain(base.wildcards())
            .chain(opens)
        {
            let w = schema.wildcard(w);
            if let Namespaces::Only(l) | Namespaces::Not(l) = &w.namespaces {
                namespaces.extend(l.iter().cloned());
            }
            names.extend(w.not_names.iter().cloned());
            defined |= w.not_defined;
        }
        if defined {
            names.extend(schema.global_elements.keys().cloned());
        }
        let fresh: Arc<str> = Arc::from("\u{1}");
        for ns in namespaces {
            names.insert((ns, fresh.clone()));
        }
        let start = ((self.start(), false), (base.start(), false));
        if !self.live(&start.0.0) {
            return Restricts::Yes;
        }
        type State = (Vec<usize>, bool);
        let mut seen: HashSet<(State, State)> = HashSet::from([start.clone()]);
        let mut queue = vec![start];
        while let Some((r, b)) = queue.pop() {
            if self.accepts(&r.0) && !base.accepts(&b.0) {
                return Restricts::No(
                    "the content model allows children to end where the base type's does not"
                        .into(),
                );
            }
            for name in &names {
                let Some((matched, next_r)) = self.step_open(schema, &r, name, open) else {
                    continue;
                };
                if !self.live(&next_r.0) {
                    continue;
                }
                let Some((matched_b, next_b)) = base.step_open(schema, &b, name, base_open) else {
                    let what = if name.1 == fresh {
                        "an element".to_owned()
                    } else {
                        show(name)
                    };
                    return Restricts::No(format!(
                        "the content model allows {what} where the base type's does not"
                    ));
                };
                if let Err(m) = particle_restricts(schema, matched, matched_b) {
                    return Restricts::No(m);
                }
                if seen.len() >= MAX_SUBSETS {
                    return Restricts::Unchecked;
                }
                let next = (next_r, next_b);
                if seen.insert(next.clone()) {
                    queue.push(next);
                }
            }
        }
        Restricts::Yes
    }
}

impl Nfa {
    /// The states from which the automaton can still reach its end.
    fn live(&self) -> Vec<bool> {
        let mut back: Vec<Vec<usize>> = vec![Vec::new(); self.empty.len()];
        for (s, targets) in self.empty.iter().enumerate() {
            for &t in targets {
                back[t].push(s);
            }
        }
        for (s, moves) in self.moves.iter().enumerate() {
            for m in moves {
                back[m.2].push(s);
            }
        }
        let mut live = vec![false; self.empty.len()];
        let mut stack = vec![self.accept];
        while let Some(s) = stack.pop() {
            if !std::mem::replace(&mut live[s], true) {
                stack.extend(back[s].iter().copied());
            }
        }
        live
    }

    /// The states reachable from `states` without reading, in order.
    fn set(&self, states: Vec<usize>) -> Vec<usize> {
        self.closure(states)
            .iter()
            .enumerate()
            .filter(|(_, on)| **on)
            .map(|(s, _)| s)
            .collect()
    }
}
