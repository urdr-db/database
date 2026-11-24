//! Words that fit a pattern: wildcards and fuzzy words (FT-04).
//!
//! A [`TermPattern`] stands for many search forms: `n?bi` for every word
//! of four letters starting `n` and ending `bi`, `vesmyr~1` for every
//! word at most one edit away from `vesmyr`. A search first *expands* the
//! pattern into the words of the index that fit it, then looks those up
//! like a prefix's words.
//!
//! Expanding walks the index's words in order without reading each one:
//! [`TermPattern::step`] says, for a word found, whether it fits and the
//! smallest later word that could still fit, so the walk seeks straight
//! past every run of words that cannot. A pattern that starts with
//! literal letters reads only the words starting with them; a leading
//! `*` or `?` must look at every word.
//!
//! Both kinds are small automata over the characters of a search form: a
//! set of places in the pattern for wildcards, and the edits used so far
//! at each place of the word for fuzzy words (Levenshtein distance:
//! inserting, deleting or changing one character is one edit).

use std::fmt;

/// Most edits a fuzzy word may allow.
pub const MAX_EDITS: u8 = 2;

/// One piece of a wildcard pattern.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Piece {
    /// This character.
    Char(char),
    /// Any one character (`?`).
    One,
    /// Any characters, none too (`*`).
    Any,
}

/// A pattern of search forms.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum TermPattern {
    /// Characters, `?` for any one and `*` for any number.
    Wildcard(Vec<Piece>),
    /// Words at most `edits` edits away from `word`.
    Fuzzy {
        /// The word, in search form.
        word: Vec<char>,
        /// Most edits.
        edits: u8,
    },
}

impl fmt::Debug for TermPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

impl fmt::Display for TermPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TermPattern::Wildcard(pieces) => {
                for p in pieces {
                    match p {
                        Piece::Char(c) => write!(f, "{c}")?,
                        Piece::One => f.write_str("?")?,
                        Piece::Any => f.write_str("*")?,
                    }
                }
                Ok(())
            }
            TermPattern::Fuzzy { word, edits } => {
                let w: String = word.iter().collect();
                write!(f, "{w}~{edits}")
            }
        }
    }
}

/// What [`TermPattern::step`] found out about a word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Whether the word fits the pattern.
    pub fits: bool,
    /// The smallest word after it that could fit, or `None` when no
    /// later word can.
    pub next: Option<String>,
}

/// The edits an automaton state has used, per place: `edits[i]` is the
/// fewest edits that turn what was read into the first `i` characters of
/// the fuzzy word.
type Edits = Vec<u8>;

#[derive(Debug, Clone)]
enum State {
    /// Places in a wildcard pattern, sorted, after following `*`.
    Places(Vec<usize>),
    Edits(Edits),
}

impl TermPattern {
    /// A wildcard pattern from `text`, where `?` stands for one character
    /// and `*` for any number; the other characters are taken as they
    /// are, so they must be in search form already.
    pub fn wildcard(text: &str) -> Self {
        let mut pieces = Vec::new();
        for c in text.chars() {
            let p = match c {
                '?' => Piece::One,
                '*' => Piece::Any,
                c => Piece::Char(c),
            };
            // `**` is `*`.
            if p == Piece::Any && pieces.last() == Some(&Piece::Any) {
                continue;
            }
            pieces.push(p);
        }
        TermPattern::Wildcard(pieces)
    }

    /// Words at most `edits` edits from `word` (in search form). `edits`
    /// above [`MAX_EDITS`] is taken as `MAX_EDITS`.
    pub fn fuzzy(word: &str, edits: u8) -> Self {
        TermPattern::Fuzzy {
            word: word.chars().collect(),
            edits: edits.min(MAX_EDITS),
        }
    }

    /// The edits a fuzzy word allows when none are given: none for words
    /// of one or two characters, one up to five, two above.
    pub fn auto_edits(word: &str) -> u8 {
        match word.chars().count() {
            0..=2 => 0,
            3..=5 => 1,
            _ => 2,
        }
    }

    fn start(&self) -> State {
        match self {
            TermPattern::Wildcard(_) => {
                let mut places = vec![0];
                self.close(&mut places);
                State::Places(places)
            }
            TermPattern::Fuzzy { word, .. } => State::Edits(
                (0..=word.len())
                    .map(|i| u8::try_from(i).unwrap_or(u8::MAX))
                    .collect(),
            ),
        }
    }

    /// Adds the places after each `*` among `places` (a `*` may match
    /// nothing), sorted without repeats.
    fn close(&self, places: &mut Vec<usize>) {
        let TermPattern::Wildcard(pieces) = self else {
            return;
        };
        let mut i = 0;
        while i < places.len() {
            let p = places[i];
            if pieces.get(p) == Some(&Piece::Any) && !places.contains(&(p + 1)) {
                places.push(p + 1);
            }
            i += 1;
        }
        places.sort_unstable();
        places.dedup();
    }

    fn next(&self, state: &State, c: char) -> State {
        match (self, state) {
            (TermPattern::Wildcard(pieces), State::Places(places)) => {
                let mut out = Vec::new();
                for &p in places {
                    match pieces.get(p) {
                        Some(Piece::Any) => out.push(p),
                        Some(Piece::One) => out.push(p + 1),
                        Some(Piece::Char(x)) if *x == c => out.push(p + 1),
                        _ => {}
                    }
                }
                self.close(&mut out);
                State::Places(out)
            }
            (TermPattern::Fuzzy { word, edits }, State::Edits(e)) => {
                let cap = edits.saturating_add(1);
                let mut out = Vec::with_capacity(e.len());
                // Reading `c` as an extra character.
                out.push(e[0].saturating_add(1).min(cap));
                for i in 1..e.len() {
                    let same = if word[i - 1] == c {
                        e[i - 1]
                    } else {
                        e[i - 1].saturating_add(1)
                    };
                    let extra = e[i].saturating_add(1);
                    let missing = out[i - 1].saturating_add(1);
                    out.push(same.min(extra).min(missing).min(cap));
                }
                State::Edits(out)
            }
            _ => state.clone(),
        }
    }

    fn alive(&self, state: &State) -> bool {
        match (self, state) {
            (_, State::Places(p)) => !p.is_empty(),
            (TermPattern::Fuzzy { edits, .. }, State::Edits(e)) => e.iter().any(|x| x <= edits),
            _ => false,
        }
    }

    fn accepts(&self, state: &State) -> bool {
        match (self, state) {
            (TermPattern::Wildcard(pieces), State::Places(p)) => p.contains(&pieces.len()),
            (TermPattern::Fuzzy { edits, .. }, State::Edits(e)) => {
                e.last().is_some_and(|x| x <= edits)
            }
            _ => false,
        }
    }

    /// Whether every character keeps `state` alive.
    fn any_char(&self, state: &State) -> bool {
        match (self, state) {
            (TermPattern::Wildcard(pieces), State::Places(p)) => p
                .iter()
                .any(|&i| matches!(pieces.get(i), Some(Piece::Any | Piece::One))),
            // A character read as an extra or changed one.
            (TermPattern::Fuzzy { edits, .. }, State::Edits(e)) => e.iter().any(|x| x < edits),
            _ => false,
        }
    }

    /// The characters, sorted, that keep `state` alive when
    /// [`any_char`](Self::any_char) is false.
    fn chars(&self, state: &State) -> Vec<char> {
        let mut out = Vec::new();
        match (self, state) {
            (TermPattern::Wildcard(pieces), State::Places(p)) => {
                for &i in p {
                    if let Some(Piece::Char(c)) = pieces.get(i) {
                        out.push(*c);
                    }
                }
            }
            (TermPattern::Fuzzy { word, edits }, State::Edits(e)) => {
                for (i, x) in e.iter().enumerate() {
                    if x <= edits && i < word.len() {
                        out.push(word[i]);
                    }
                }
            }
            _ => {}
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether search form `term` fits the pattern.
    pub fn matches(&self, term: &str) -> bool {
        let mut s = self.start();
        for c in term.chars() {
            s = self.next(&s, c);
            if !self.alive(&s) {
                return false;
            }
        }
        self.accepts(&s)
    }

    /// Where a walk of the index's words starts: after the lemma keys,
    /// which start with [`LEMMA_MARK`](crate::search::LEMMA_MARK) and are
    /// not words. The index has no empty word, so the walk need not
    /// start before them.
    pub fn first(&self) -> String {
        char::from_u32(u32::from(crate::search::LEMMA_MARK) + 1)
            .map(String::from)
            .unwrap_or_default()
    }

    /// Whether `term`, a word of the index, fits, and the smallest later
    /// word that could, so a walk in order can seek past the rest.
    pub fn step(&self, term: &str) -> Step {
        let chars: Vec<char> = term.chars().collect();
        let mut states = vec![self.start()];
        for &c in &chars {
            let s = self.next(states.last().unwrap_or(&State::Places(Vec::new())), c);
            if !self.alive(&s) {
                break;
            }
            states.push(s);
        }
        // `states[i]` is the state after the first `i` characters; all
        // of them alive.
        let read = states.len() - 1;
        let fits = read == chars.len() && states.last().is_some_and(|s| self.accepts(s));
        // The smallest string after `term` whose prefix stays alive.
        if read == chars.len() {
            // Longer words starting with `term` come next, if any can fit.
            let last = &states[read];
            if self.any_char(last) || !self.chars(last).is_empty() {
                let mut next = term.to_owned();
                next.push('\0');
                return Step {
                    fits,
                    next: Some(next),
                };
            }
        }
        // Change the character at `i` to the smallest larger one that
        // keeps the prefix alive, from the last place back.
        let mut i = read.min(chars.len().saturating_sub(1));
        if chars.is_empty() {
            return Step { fits, next: None };
        }
        loop {
            let s = &states[i];
            let after = chars[i];
            let c = if self.any_char(s) {
                successor(after)
            } else {
                self.chars(s).into_iter().find(|&c| c > after)
            };
            if let Some(c) = c {
                let mut next: String = chars[..i].iter().collect();
                next.push(c);
                // No word between this and its shortest continuation that
                // stays alive can fit: seek straight there.
                let mut s = self.next(s, c);
                while next.len() < crate::search::MAX_TERM
                    && !self.accepts(&s)
                    && !self.any_char(&s)
                {
                    let Some(&c) = self.chars(&s).first() else {
                        break;
                    };
                    next.push(c);
                    s = self.next(&s, c);
                }
                return Step {
                    fits,
                    next: Some(next),
                };
            }
            if i == 0 {
                return Step { fits, next: None };
            }
            i -= 1;
        }
    }
}

/// The next character after `c`, skipping surrogates.
fn successor(c: char) -> Option<char> {
    let mut n = u32::from(c) + 1;
    if (0xD800..0xE000).contains(&n) {
        n = 0xE000;
    }
    char::from_u32(n)
}

/// Every word of a sorted word list that fits `pattern`, at most `max`,
/// found as an index would find them: `next(from)` gives the smallest word
/// at or after `from`.
///
/// # Errors
/// `Err(())` when more than `max` words fit, or what `next` returns.
pub fn expand<E>(
    pattern: &TermPattern,
    max: usize,
    mut next: impl FnMut(&str) -> Result<Option<String>, E>,
    too_many: impl Fn() -> E,
) -> Result<Vec<String>, E> {
    let mut out = Vec::new();
    let mut from = pattern.first();
    while let Some(term) = next(&from)? {
        let step = pattern.step(&term);
        if step.fits {
            if out.len() == max {
                return Err(too_many());
            }
            out.push(term);
        }
        match step.next {
            Some(n) => from = n,
            None => break,
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

    use std::collections::BTreeSet;

    use super::*;

    fn levenshtein(a: &str, b: &str) -> usize {
        let a: Vec<char> = a.chars().collect();
        let b: Vec<char> = b.chars().collect();
        let mut prev: Vec<usize> = (0..=b.len()).collect();
        for i in 1..=a.len() {
            let mut cur = vec![i; b.len() + 1];
            for j in 1..=b.len() {
                let same = prev[j - 1] + usize::from(a[i - 1] != b[j - 1]);
                cur[j] = same.min(prev[j] + 1).min(cur[j - 1] + 1);
            }
            prev = cur;
        }
        prev[b.len()]
    }

    fn walk(p: &TermPattern, words: &BTreeSet<String>) -> (Vec<String>, usize) {
        let mut seeks = 0;
        let found = expand::<()>(
            p,
            usize::MAX,
            |from| {
                seeks += 1;
                Ok(words.range(from.to_owned()..).next().cloned())
            },
            || (),
        )
        .unwrap();
        (found, seeks)
    }

    #[test]
    fn wildcards() {
        let p = TermPattern::wildcard("n?b*");
        assert!(p.matches("nebe"));
        assert!(p.matches("nab"));
        assert!(!p.matches("nb"));
        assert!(!p.matches("anebe"));
        let p = TermPattern::wildcard("*be");
        assert!(p.matches("be") && p.matches("nebe") && !p.matches("bex"));
        assert!(TermPattern::wildcard("ne*e").matches("neskore"));
        assert!(!TermPattern::wildcard("ne*e").matches("nebi"));
    }

    #[test]
    fn fuzzy_words() {
        let p = TermPattern::fuzzy("vesmyr", 1);
        assert!(p.matches("vesmir"));
        assert!(p.matches("vesmyr"));
        assert!(p.matches("vesmyry"));
        assert!(p.matches("esmyr"));
        assert!(!p.matches("vasmir"));
        assert_eq!(TermPattern::auto_edits("ab"), 0);
        assert_eq!(TermPattern::auto_edits("nebe"), 1);
        assert_eq!(TermPattern::auto_edits("vesmyr"), 2);
    }

    #[test]
    fn walks_skip_words_that_cannot_fit() {
        let words: BTreeSet<String> = [
            "a",
            "aa",
            "ab",
            "nabi",
            "nebe",
            "nebi",
            "nebíčko",
            "neboť",
            "nic",
            "zeme",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        let (found, seeks) = walk(&TermPattern::wildcard("n?bi"), &words);
        assert_eq!(found, ["nabi", "nebi"]);
        assert!(seeks < words.len(), "{seeks}");
    }

    proptest::proptest! {
        #[test]
        fn walks_find_what_matching_every_word_finds(
            // Index words are never empty.
            words in proptest::collection::btree_set("[abnč]{1,6}", 0..60),
            pattern in "[abnč?*]{0,5}",
            word in "[abnč]{0,5}",
            edits in 0u8..=2,
        ) {
            for p in [TermPattern::wildcard(&pattern), TermPattern::fuzzy(&word, edits)] {
                let want: Vec<String> = words.iter().filter(|w| p.matches(w)).cloned().collect();
                let (found, _) = walk(&p, &words);
                proptest::prop_assert_eq!(&found, &want, "{}", p);
            }
            let p = TermPattern::fuzzy(&word, edits);
            for w in &words {
                proptest::prop_assert_eq!(p.matches(w), levenshtein(w, &word) <= usize::from(edits), "{} {}", w, word);
            }
        }
    }
}
