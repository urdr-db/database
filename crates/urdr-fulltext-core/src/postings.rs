//! The postings a search reads: for one term, or for every word starting
//! with a prefix, the units holding it and the word positions in each.
//!
//! A common word occurs in millions of units. Kept as a map from unit to a
//! list of positions, that is millions of small allocations to make,
//! search and free for each query. [`Postings`] keeps the units in one
//! sorted list and all positions in another, so reading a term is a few
//! appends, and a phrase is matched by walking its rarest word's units and
//! seeking each other word's list forward to the same unit.

/// A unit: document and the unit's number in it (its place in document
/// order among the document's units).
pub type UnitKey = (u64, u32);

/// The units holding a word, in (document, unit) order, with each unit's
/// number of words and the word's positions in it, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Postings {
    units: Vec<UnitKey>,
    /// Each unit's number of words, which ranking needs.
    lens: Vec<u32>,
    /// Where each unit's positions end in `positions`.
    ends: Vec<usize>,
    positions: Vec<u32>,
    /// Whether the units were added in order, each once: otherwise
    /// [`finish`](Self::finish) sorts them.
    sorted: bool,
}

impl Postings {
    pub fn new() -> Self {
        Self {
            sorted: true,
            ..Self::default()
        }
    }

    /// Postings with room for `units` units and `positions` positions, so
    /// that filling them moves nothing.
    pub fn with_capacity(units: usize, positions: usize) -> Self {
        Self {
            units: Vec::with_capacity(units),
            lens: Vec::with_capacity(units),
            ends: Vec::with_capacity(units),
            positions: Vec::with_capacity(positions),
            sorted: true,
        }
    }

    /// How many units.
    pub fn len(&self) -> usize {
        self.units.len()
    }

    /// Whether no unit holds the word.
    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    /// Unit number `i` (in order).
    pub fn unit(&self, i: usize) -> Option<UnitKey> {
        self.units.get(i).copied()
    }

    /// The postings of the units that `keep` holds too.
    pub fn within(&self, keep: &Postings) -> Postings {
        let mut keep = Within::new(keep);
        let mut out = Postings::new();
        for (i, (unit, ps)) in self.iter().enumerate() {
            if keep.has(unit) {
                out.push(unit, self.words(i), ps);
            }
        }
        out
    }

    /// Unit number `i` (in order) and its positions.
    pub fn get(&self, i: usize) -> Option<(UnitKey, &[u32])> {
        let unit = *self.units.get(i)?;
        let start = if i == 0 { 0 } else { self.ends[i - 1] };
        Some((unit, &self.positions[start..self.ends[i]]))
    }

    /// The number of words of unit number `i` (in order).
    pub fn words(&self, i: usize) -> u32 {
        self.lens.get(i).copied().unwrap_or(0)
    }

    /// Each unit, in order, with its positions.
    pub fn iter(&self) -> impl Iterator<Item = (UnitKey, &[u32])> + '_ {
        (0..self.units.len()).filter_map(|i| self.get(i))
    }

    /// Adds positions `ps` (in order) of `unit`, which has `words` words.
    /// Units may come in any order, and a unit more than once; added in
    /// order, with a unit's later positions following its earlier ones,
    /// they cost nothing more to put in order.
    pub fn push(&mut self, unit: UnitKey, words: u32, ps: &[u32]) {
        if let Some(&last) = self.units.last() {
            if last == unit {
                // The last unit's positions start where the one before
                // it ends.
                let start = self.ends.len().checked_sub(2).map_or(0, |i| self.ends[i]);
                let follows = match (self.positions[start..].last(), ps.first()) {
                    (Some(l), Some(p)) => p > l,
                    _ => true,
                };
                if follows {
                    self.positions.extend_from_slice(ps);
                    if let Some(end) = self.ends.last_mut() {
                        *end = self.positions.len();
                    }
                    return;
                }
                self.sorted = false;
            } else if unit < last {
                self.sorted = false;
            }
        }
        self.positions.extend_from_slice(ps);
        self.units.push(unit);
        self.lens.push(words);
        self.ends.push(self.positions.len());
    }

    /// The postings in order: each unit once, with its positions in
    /// order, each once.
    pub fn finish(self) -> Self {
        if self.sorted {
            return self;
        }
        let mut runs: Vec<(UnitKey, usize, usize, u32)> = (0..self.units.len())
            .map(|i| {
                let start = if i == 0 { 0 } else { self.ends[i - 1] };
                (self.units[i], start, self.ends[i], self.lens[i])
            })
            .collect();
        runs.sort_by_key(|r| r.0);
        let mut out = Self::new();
        out.units.reserve(runs.len());
        out.lens.reserve(runs.len());
        out.ends.reserve(runs.len());
        out.positions.reserve(self.positions.len());
        for group in runs.chunk_by(|a, b| a.0 == b.0) {
            let start = out.positions.len();
            for &(_, s, e, _) in group {
                out.positions.extend_from_slice(&self.positions[s..e]);
            }
            if group.len() > 1 {
                out.positions[start..].sort_unstable();
                let mut kept = start;
                for i in start..out.positions.len() {
                    if kept == start || out.positions[i] != out.positions[kept - 1] {
                        out.positions[kept] = out.positions[i];
                        kept += 1;
                    }
                }
                out.positions.truncate(kept);
            }
            out.units.push(group[0].0);
            out.lens.push(group[0].3);
            out.ends.push(out.positions.len());
        }
        out
    }

    /// The place of the first unit at or after `unit`, looking from place
    /// `from` on: a step that doubles until it passes `unit`, then a
    /// binary search, so seeking far costs little more than seeking near.
    pub fn seek(&self, from: usize, unit: UnitKey) -> usize {
        let rest = self.units.get(from..).unwrap_or_default();
        let mut lo = 0;
        let mut step = 1;
        while lo + step <= rest.len() && rest[lo + step - 1] < unit {
            lo += step;
            step *= 2;
        }
        let hi = (lo + step).min(rest.len());
        from + lo + rest[lo..hi].partition_point(|u| *u < unit)
    }
}

/// Asks of units in increasing order whether some postings hold them,
/// seeking forward through those postings from the last unit asked.
#[derive(Debug)]
pub struct Within<'a> {
    keep: &'a Postings,
    at: usize,
    last: Option<UnitKey>,
}

impl<'a> Within<'a> {
    pub fn new(keep: &'a Postings) -> Self {
        Self {
            keep,
            at: 0,
            last: None,
        }
    }

    /// Seeks to the first unit at or after `unit`, from the start again
    /// when `unit` comes before the last one asked.
    fn seek(&mut self, unit: UnitKey) -> Option<UnitKey> {
        if self.last.is_some_and(|l| unit < l) {
            self.at = 0;
        } else if let Some(here) = self.keep.unit(self.at)
            && here >= unit
        {
            // Every unit before this one comes before the last one asked,
            // so before `unit` too: most asks end here.
            self.last = Some(unit);
            return Some(here);
        }
        self.last = Some(unit);
        self.at = self.keep.seek(self.at, unit);
        self.keep.unit(self.at)
    }

    /// Whether the postings hold `unit`.
    pub fn has(&mut self, unit: UnitKey) -> bool {
        self.seek(unit) == Some(unit)
    }

    /// Whether the postings hold a unit in `from..=to`.
    pub fn any_in(&mut self, from: UnitKey, to: UnitKey) -> bool {
        self.seek(from).is_some_and(|u| u <= to)
    }
}

/// Calls `f` with each unit where the terms whose postings are `words`
/// (two or more), each with its offset from the phrase's first word,
/// occur at those offsets, the unit's number of words, and how often they
/// do. The first term's offset must be 0. The rarest term's units are
/// walked, in order, and each other term's list is sought forward to the
/// same unit.
pub fn phrases(words: &[(&Postings, u32)], mut f: impl FnMut(UnitKey, u32, u32)) {
    let Some(rare) = (0..words.len()).min_by_key(|&w| words[w].0.len()) else {
        return;
    };
    let offsets: Vec<u32> = words.iter().map(|&(_, o)| o).collect();
    let mut at = vec![0usize; words.len()];
    let mut lists: Vec<&[u32]> = vec![&[]; words.len()];
    'units: for (i, (unit, ps)) in words[rare].0.iter().enumerate() {
        for (w, (list, _)) in words.iter().enumerate() {
            if w == rare {
                lists[w] = ps;
                continue;
            }
            at[w] = list.seek(at[w], unit);
            match list.get(at[w]) {
                Some((u, ps)) if u == unit => lists[w] = ps,
                _ => continue 'units,
            }
        }
        let count = phrase_count(&lists, &offsets);
        if count > 0 {
            f(unit, words[rare].0.words(i), count);
        }
    }
}

/// How often, in one unit, the terms with positions `lists` occur at
/// `offsets` from a phrase's start: the positions of the first term (at
/// offset 0) where every other term is at its offset from it.
fn phrase_count(lists: &[&[u32]], offsets: &[u32]) -> u32 {
    let Some((first, rest)) = lists.split_first() else {
        return 0;
    };
    let mut count = 0;
    'start: for &p in *first {
        for (ps, &d) in rest.iter().zip(&offsets[1..]) {
            let Some(want) = p.checked_add(d) else {
                continue 'start;
            };
            if ps.binary_search(&want).is_err() {
                continue 'start;
            }
        }
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::collections::BTreeMap;

    use super::*;

    type Model = BTreeMap<UnitKey, Vec<u32>>;

    fn model(p: &Postings) -> Model {
        p.iter().map(|(u, ps)| (u, ps.to_vec())).collect()
    }

    fn unit() -> impl proptest::strategy::Strategy<Value = UnitKey> {
        (0u64..6, 0u32..6)
    }

    /// A unit's number of words, the same wherever it is added.
    fn words_of(u: UnitKey) -> u32 {
        (u.0 * 7 + u64::from(u.1)) as u32 + 1
    }

    fn adds() -> impl proptest::strategy::Strategy<Value = Vec<(UnitKey, Vec<u32>)>> {
        proptest::collection::vec(
            (unit(), proptest::collection::btree_set(0u32..40, 0..6)),
            0..40,
        )
        .prop_map(|v| {
            v.into_iter()
                .map(|(u, ps)| (u, ps.into_iter().collect()))
                .collect()
        })
    }

    use proptest::strategy::Strategy;

    proptest::proptest! {
        /// Whatever order units and positions come in, the postings hold
        /// each unit once, in order, with the union of its positions in
        /// order.
        #[test]
        fn postings_are_put_in_order(adds in adds()) {
            let mut p = Postings::new();
            let mut want = Model::new();
            for (u, ps) in &adds {
                p.push(*u, words_of(*u), ps);
                want.entry(*u).or_default().extend(ps);
            }
            for ps in want.values_mut() {
                ps.sort_unstable();
                ps.dedup();
            }
            let p = p.finish();
            proptest::prop_assert_eq!(model(&p), want);
            proptest::prop_assert!(p.units.windows(2).all(|w| w[0] < w[1]));
            for (i, u) in p.units.iter().enumerate() {
                proptest::prop_assert_eq!(p.words(i), words_of(*u));
            }
        }

        /// Seeking finds the first unit at or after the one sought.
        #[test]
        fn seeking_finds_the_first_unit_not_before(
            adds in adds(),
            from in 0usize..50,
            sought in unit(),
        ) {
            let mut p = Postings::new();
            for (u, ps) in &adds {
                p.push(*u, words_of(*u), ps);
            }
            let p = p.finish();
            let from = from.min(p.len());
            let want = (from..p.len()).find(|&i| p.units[i] >= sought).unwrap_or(p.len());
            proptest::prop_assert_eq!(p.seek(from, sought), want);
        }

        /// Phrases are found as by checking every unit of the first word.
        #[test]
        fn phrases_match_a_check_of_every_unit(
            words in proptest::collection::vec(adds(), 2..4),
        ) {
            let lists: Vec<Postings> = words
                .iter()
                .map(|adds| {
                    let mut p = Postings::new();
                    for (u, ps) in adds {
                        p.push(*u, words_of(*u), ps);
                    }
                    p.finish()
                })
                .collect();
            let models: Vec<Model> = lists.iter().map(model).collect();
            let mut want = BTreeMap::new();
            for (u, first) in &models[0] {
                let count = first
                    .iter()
                    .filter(|&&p| {
                        models[1..].iter().enumerate().all(|(i, m)| {
                            m.get(u).is_some_and(|ps| ps.contains(&(p + 1 + i as u32)))
                        })
                    })
                    .count() as u32;
                if count > 0 {
                    want.insert(*u, count);
                }
            }
            let refs: Vec<(&Postings, u32)> = lists.iter().zip(0..).collect();
            let mut got = BTreeMap::new();
            phrases(&refs, |u, w, n| {
                assert_eq!(w, words_of(u));
                got.insert(u, n);
            });
            proptest::prop_assert_eq!(got, want);
        }
    }

    proptest::proptest! {
        /// Postings within others hold exactly the units both hold, and
        /// the asking order does not matter.
        #[test]
        fn postings_within_others_keep_the_units_both_hold(
            a in adds(),
            b in adds(),
            asked in proptest::collection::vec((unit(), unit()), 0..20),
        ) {
            let make = |adds: &[(UnitKey, Vec<u32>)]| {
                let mut p = Postings::new();
                for (u, ps) in adds {
                    p.push(*u, words_of(*u), ps);
                }
                p.finish()
            };
            let (a, b) = (make(&a), make(&b));
            let (ma, mb) = (model(&a), model(&b));
            let want: Model = ma.into_iter().filter(|(u, _)| mb.contains_key(u)).collect();
            let got = a.within(&b);
            proptest::prop_assert_eq!(model(&got), want);
            for (i, u) in got.units.iter().enumerate() {
                proptest::prop_assert_eq!(got.words(i), words_of(*u));
            }
            let mut within = Within::new(&b);
            for (x, y) in asked {
                let (from, to) = (x.min(y), x.max(y));
                proptest::prop_assert_eq!(within.has(x), mb.contains_key(&x));
                proptest::prop_assert_eq!(
                    within.any_in(from, to),
                    mb.range(from..=to).next().is_some()
                );
            }
        }
    }

    #[test]
    fn a_unit_split_into_pieces_stays_one_unit() {
        let mut p = Postings::new();
        p.push((1, 2), 10, &[1, 5]);
        p.push((1, 2), 10, &[9]);
        p.push((1, 3), 4, &[0]);
        assert!(p.sorted);
        assert_eq!((p.words(0), p.words(1)), (10, 4));
        assert_eq!(p.get(0), Some(((1, 2), &[1, 5, 9][..])));
        assert_eq!(p.get(1), Some(((1, 3), &[0][..])));
        assert_eq!(p.get(2), None);
    }
}
