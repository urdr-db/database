//! Searching analyzed text: queries, matching, BM25 ranking and
//! snippets (FT-02, FT-03, decision 66).
//!
//! [`TextSearch`] reads and analyzes units as a full-text definition
//! says. [`TextSearch::search_units`] searches units held in memory. An
//! inverted index looks up the postings a query needs ([`Needed`]) its
//! own way, then ranks them with the same [`combine`] and [`rank`], so a
//! search gives the same answer with or without an index.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::ops::Range;

use urdr_xdm::{NodeKey, TreeSource};

use crate::analysis::{AnalysisConfig, Language};
use crate::def::FullTextDef;
use crate::error::{Result, TextError};
use crate::pattern::{TermPattern, expand};
use crate::postings::{Postings, UnitKey, Within, phrases};
use crate::unit::{self, Langs, NameLists, Out, UnitText, Words};

/// Most bytes of a term in the index. Longer words are cut, on a character
/// boundary, both when indexed and when searched for.
pub const MAX_TERM: usize = 100;

/// Most distinct words a prefix search may expand to.
pub const MAX_PREFIX_TERMS: usize = 10_000;

/// BM25 term-frequency saturation.
const K1: f64 = 1.2;
/// BM25 length normalization.
const B: f64 = 0.75;

/// `term` cut to [`MAX_TERM`] bytes on a character boundary.
pub fn cut_term(term: &str) -> &str {
    if term.len() <= MAX_TERM {
        return term;
    }
    let mut end = MAX_TERM;
    while !term.is_char_boundary(end) {
        end -= 1;
    }
    &term[..end]
}

/// What a pair term starts with: a character no word has, so pair terms
/// sort before every word and are never a word, nor start with a prefix.
/// Unlike [`LEMMA_MARK`], so a pair is never taken for a lemma.
const PAIR_MARK: char = '\u{2}';

/// The first term past every lemma key and pair term: walks through the
/// words in order start here or after.
pub const KEYS_END: &str = "\u{3}";

/// `from`, or [`KEYS_END`] when `from` sorts before it, so a walk through
/// the words from there leaves out the lemma keys and pair terms.
pub fn past_keys(from: &str) -> &str {
    if from < KEYS_END { KEYS_END } else { from }
}

/// Puts in `out` the term an index keeps for common words `first` and
/// `second` one right after the other, at the position of `first`; false,
/// leaving `out` empty, when it would be longer than [`MAX_TERM`].
fn pair_term_into(first: &str, second: &str, out: &mut String) -> bool {
    out.clear();
    if PAIR_MARK.len_utf8() + first.len() + 1 + second.len() > MAX_TERM {
        return false;
    }
    out.push(PAIR_MARK);
    out.push_str(first);
    out.push(' ');
    out.push_str(second);
    true
}

/// Finds, word by word, each two common words one right after the other
/// (stop words of any language, [`AnalysisConfig::is_common`]), which an
/// index also keeps as one pair term at the position of the first. A
/// phrase of common words, such as `a a` or `k tomu`, then reads the
/// pair's short postings instead of each word's long ones (decision
/// `fulltext-common-pairs`).
#[derive(Debug, Default)]
pub struct Pairs {
    /// The position of the last word, when it was common.
    last: Option<u32>,
    last_term: String,
    pair: String,
}

impl Pairs {
    /// Forgets the last word, as a new unit starts.
    pub fn clear(&mut self) {
        self.last = None;
    }

    /// Word `term` (cut to [`MAX_TERM`]) at `position` of the unit: the
    /// pair term it ends, with the position of the word before, if any.
    pub fn next(
        &mut self,
        config: &AnalysisConfig,
        term: &str,
        position: u32,
    ) -> Option<(&str, u32)> {
        if !config.is_common(term) {
            self.last = None;
            return None;
        }
        let before = self.last.replace(position);
        let found = match before {
            Some(p) if p.checked_add(1) == Some(position) => {
                pair_term_into(&self.last_term, term, &mut self.pair).then_some(p)
            }
            _ => None,
        };
        self.last_term.clear();
        self.last_term.push_str(term);
        found.map(|p| (self.pair.as_str(), p))
    }
}

/// The terms phrase `seq` (search forms, cut to [`MAX_TERM`]) is looked
/// up by, each with its offset from the phrase's first word, in order of
/// offset: the pair term of each two common words one right after the
/// other ([`Pairs`]), and every other word alone. They occur at those
/// offsets exactly where the phrase does.
pub fn phrase_terms(config: &AnalysisConfig, seq: &[(String, bool)]) -> Vec<(String, u32)> {
    let mut out: Vec<(String, u32)> = Vec::with_capacity(seq.len());
    let mut covered = vec![false; seq.len()];
    let mut pair = String::new();
    for (i, w) in seq.windows(2).enumerate() {
        if config.is_common(&w[0].0)
            && config.is_common(&w[1].0)
            && pair_term_into(&w[0].0, &w[1].0, &mut pair)
        {
            out.push((std::mem::take(&mut pair), i as u32));
            covered[i] = true;
            covered[i + 1] = true;
        }
    }
    for (i, (t, _)) in seq.iter().enumerate() {
        if !covered[i] {
            out.push((t.clone(), i as u32));
        }
    }
    out.sort_by_key(|&(_, o)| o);
    out
}

/// The analyzers of one full-text definition, for reading and searching
/// units.
#[derive(Clone)]
pub struct TextSearch {
    def: FullTextDef,
    config: AnalysisConfig,
    lists: NameLists,
}

impl fmt::Debug for TextSearch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextSearch")
            .field("def", &self.def)
            .finish_non_exhaustive()
    }
}

impl TextSearch {
    /// Analyzers for searching nodes directly, without an index
    /// ([`search_units`](Self::search_units)): units are read and
    /// analyzed as `def` says, and its unit paths are not used.
    pub fn new(def: FullTextDef) -> Self {
        let config = def.analysis();
        let lists = NameLists::new(&def);
        Self { def, config, lists }
    }

    /// The definition.
    pub fn def(&self) -> &FullTextDef {
        &self.def
    }

    /// The analyzers.
    pub fn analysis(&self) -> &AnalysisConfig {
        &self.config
    }

    /// The text and words of unit `node` of `tree`, as an index with
    /// this definition reads it.
    pub fn read_tree<T: TreeSource + ?Sized>(&self, tree: &T, node: NodeKey) -> UnitText {
        self.read_with(tree, node, &mut Langs::default())
    }

    /// [`read_tree`](Self::read_tree), remembering the languages of `tree` met in
    /// `langs` for the next unit of the same tree.
    pub fn read_with<T: TreeSource + ?Sized>(
        &self,
        tree: &T,
        node: NodeKey,
        langs: &mut Langs,
    ) -> UnitText {
        unit::read(tree, node, &self.def, &self.lists, &self.config, langs)
    }

    /// [`read_with`](Self::read_with), giving the words to `out.words`.
    pub fn read_into<T: TreeSource + ?Sized, W: Words>(
        &self,
        tree: &T,
        node: NodeKey,
        langs: &mut Langs,
        out: &mut Out<W>,
    ) {
        unit::read_into(tree, node, &self.def, &self.lists, &self.config, langs, out);
    }

    /// The term sequences `text` stands for: one per analyzer, without
    /// repeats, so a word is looked up in the search form of every
    /// language the index holds (Latin `caelum` as `celum` too).
    pub fn forms(&self, text: &str) -> Vec<Vec<(String, bool)>> {
        let mut out: Vec<Vec<(String, bool)>> = Vec::new();
        for l in Language::ALL {
            let a = self.config.analyzer(l);
            let seq: Vec<(String, bool)> = a
                .analyze(text)
                .into_iter()
                .map(|t| (cut_term(&t.term).to_owned(), t.stop))
                .collect();
            if !seq.is_empty() && !out.iter().any(|s| same_terms(s, &seq)) {
                out.push(seq);
            }
        }
        out
    }

    /// The term sequences a word or phrase leaf stands for: [`forms`]
    /// of [`FtQuery::Words`], [`lemma_forms`] of [`FtQuery::Lemma`], none
    /// for other queries.
    ///
    /// [`forms`]: Self::forms
    /// [`lemma_forms`]: Self::lemma_forms
    pub fn word_forms(&self, query: &FtQuery) -> Vec<Vec<(String, bool)>> {
        match query {
            FtQuery::Words(text) => self.forms(text),
            FtQuery::Lemma(text) => self.lemma_forms(text),
            _ => Vec::new(),
        }
    }

    /// The term sequences that find `text` by lemma: each word stands for
    /// its own form and its lemmas, each both as a word (a base form
    /// written in the text) and as a lemma key (a form whose lemma it
    /// is), in every language's analyzer; without a lemmatizer, a word
    /// stands for itself. At most [`MAX_LEMMA_FORMS`] sequences.
    pub fn lemma_forms(&self, text: &str) -> Vec<Vec<(String, bool)>> {
        let mut out: Vec<Vec<(String, bool)>> = Vec::new();
        for l in Language::ALL {
            let a = self.config.analyzer(l);
            let tokens = a.analyze(text);
            if tokens.is_empty() {
                continue;
            }
            let mut seqs: Vec<Vec<(String, bool)>> = vec![Vec::new()];
            for t in &tokens {
                let term = cut_term(&t.term).to_owned();
                let mut alts = vec![term.clone()];
                if a.has_lemmatizer() {
                    alts.push(lemma_key(&term));
                    for lemma in a.lemmas(&term) {
                        let lemma = cut_term(&lemma).to_owned();
                        alts.push(lemma_key(&lemma));
                        alts.push(lemma);
                    }
                }
                let mut next = Vec::new();
                'seqs: for seq in &seqs {
                    for alt in &alts {
                        if next.len() >= MAX_LEMMA_FORMS {
                            break 'seqs;
                        }
                        let mut s = seq.clone();
                        s.push((alt.clone(), t.stop));
                        next.push(s);
                    }
                }
                seqs = next;
            }
            for seq in seqs {
                if !out.iter().any(|s| same_terms(s, &seq)) {
                    out.push(seq);
                }
            }
        }
        out
    }

    /// The search forms of prefix `text`, without repeats.
    pub fn prefix_forms(&self, text: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for l in Language::ALL {
            let p = self.config.analyzer(l).normalize(text.trim());
            let p = cut_term(&p).to_owned();
            if !p.is_empty() && !out.contains(&p) {
                out.push(p);
            }
        }
        out
    }

    /// The patterns a wildcard or fuzzy word stands for, one per
    /// language's search form, without repeats; none for other queries.
    pub fn patterns(&self, query: &FtQuery) -> Vec<TermPattern> {
        let mut out: Vec<TermPattern> = Vec::new();
        match query {
            FtQuery::Wildcard(text) => {
                for l in Language::ALL {
                    let a = self.config.analyzer(l);
                    let mut form = String::new();
                    let mut piece = String::new();
                    for c in text.trim().chars() {
                        if c == '?' || c == '*' {
                            form.push_str(&a.normalize(&piece));
                            piece.clear();
                            form.push(c);
                        } else {
                            piece.push(c);
                        }
                    }
                    form.push_str(&a.normalize(&piece));
                    let p = TermPattern::wildcard(&form);
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
            }
            FtQuery::Fuzzy(text, edits) => {
                for seq in self.forms(text) {
                    if let [(term, _)] = seq.as_slice() {
                        let e = edits.unwrap_or_else(|| TermPattern::auto_edits(term));
                        let p = TermPattern::fuzzy(term, e);
                        if !out.contains(&p) {
                            out.push(p);
                        }
                    }
                }
            }
            _ => {}
        }
        out
    }

    /// The words of `query` to highlight in a snippet.
    pub fn highlight_terms(&self, query: &FtQuery) -> HighlightTerms {
        let mut out = HighlightTerms::default();
        self.collect_terms(query, &mut out);
        out
    }

    fn collect_terms(&self, query: &FtQuery, out: &mut HighlightTerms) {
        match query {
            FtQuery::Words(_) | FtQuery::Lemma(_) => {
                for seq in self.word_forms(query) {
                    out.exact.extend(seq.into_iter().map(|(t, _)| t));
                }
            }
            FtQuery::Prefix(text) => out.prefixes.extend(self.prefix_forms(text)),
            FtQuery::Wildcard(_) | FtQuery::Fuzzy(..) => out.patterns.extend(self.patterns(query)),
            FtQuery::And(qs) | FtQuery::Or(qs) | FtQuery::Near { parts: qs, .. } => {
                for q in qs {
                    self.collect_terms(q, out);
                }
            }
            FtQuery::Not(_) => {}
        }
    }

    /// Searches `units` directly, as a full-text index searches an
    /// index holding exactly these units: the positions in `units` of the
    /// matching ones with their BM25 scores, best first, ties in the
    /// order of `units`.
    ///
    /// # Errors
    /// [`TextError::Definition`] when a `NOT` has no part to subtract
    /// from, or a prefix matches more than [`MAX_PREFIX_TERMS`] words.
    pub fn search_units(&self, units: &[UnitText], query: &FtQuery) -> Result<Vec<(usize, f64)>> {
        let mut all: BTreeMap<String, BTreeMap<UnitKey, Vec<u32>>> = BTreeMap::new();
        let mut words = 0u64;
        let mut pairs = Pairs::default();
        for (i, u) in units.iter().enumerate() {
            let key = (0, u32::try_from(i).unwrap_or(u32::MAX));
            words += u.tokens.len() as u64;
            pairs.clear();
            for t in &u.tokens {
                let term = cut_term(&t.term);
                all.entry(term.to_owned())
                    .or_default()
                    .entry(key)
                    .or_default()
                    .push(t.position);
                for l in &t.lemmas {
                    all.entry(lemma_key(cut_term(l)))
                        .or_default()
                        .entry(key)
                        .or_default()
                        .push(t.position);
                }
                if let Some((pair, at)) = pairs.next(&self.config, term, t.position) {
                    all.entry(pair.to_owned())
                        .or_default()
                        .entry(key)
                        .or_default()
                        .push(at);
                }
            }
        }
        let unit_words = |u: &UnitKey| {
            units
                .get(u.1 as usize)
                .map_or(0, |u| u32::try_from(u.tokens.len()).unwrap_or(u32::MAX))
        };
        let needed = Needed::of(self, query);
        let mut lookups = Lookups::<Decoded>::default();
        for t in needed.terms {
            let mut p = Postings::new();
            for (u, ps) in all.get(&t).into_iter().flatten() {
                p.push(*u, unit_words(u), ps);
            }
            lookups.terms.insert(t, Decoded::new(p));
        }
        for (text, forms) in needed.prefixes {
            let mut found = Postings::new();
            let mut terms = HashSet::new();
            for p in forms {
                for (t, ps) in all
                    .range(p.clone()..)
                    .take_while(|(t, _)| t.starts_with(&p))
                {
                    terms.insert(t.as_bytes().to_vec());
                    if terms.len() > MAX_PREFIX_TERMS {
                        return Err(too_many_prefix_terms(&p));
                    }
                    for (u, positions) in ps {
                        found.push(*u, unit_words(u), positions);
                    }
                }
            }
            lookups.prefixes.insert(text, found.finish());
        }
        for (key, patterns) in needed.patterns {
            let mut found = Postings::new();
            let mut terms = HashSet::new();
            for p in patterns {
                let words = expand(
                    &p,
                    MAX_PREFIX_TERMS,
                    |from| {
                        Ok(all
                            .range(past_keys(from).to_owned()..)
                            .next()
                            .map(|(t, _)| t.clone()))
                    },
                    || too_many_pattern_terms(&p),
                )?;
                for t in words {
                    terms.insert(t.clone());
                    if terms.len() > MAX_PREFIX_TERMS {
                        return Err(too_many_pattern_terms(&p));
                    }
                    for (u, positions) in all.get(&t).into_iter().flatten() {
                        found.push(*u, unit_words(u), positions);
                    }
                }
            }
            lookups.patterns.insert(key, found.finish());
        }
        let mut leaves = Vec::new();
        let found = combine(self, query, &lookups, &mut leaves)?;
        let ranked = rank(found, &leaves, units.len() as u64, words);
        Ok(ranked
            .into_iter()
            .map(|((_, i), s)| (i as usize, s))
            .collect())
    }
}

fn same_terms(a: &[(String, bool)], b: &[(String, bool)]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.0 == y.0)
}

/// A full-text search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FtQuery {
    /// Words: one word, or a phrase whose words must follow each other.
    Words(String),
    /// Every word starting with this text (`neb*`).
    Prefix(String),
    /// Units matching every part; [`Not`](Self::Not) parts exclude.
    And(Vec<FtQuery>),
    /// Units matching any part.
    Or(Vec<FtQuery>),
    /// Units not matching the part; only inside [`And`](Self::And) with at
    /// least one part that is not a `Not`.
    Not(Box<FtQuery>),
    /// Words by their lemmas (FT-07): a word, or a phrase, whose words
    /// have the lemmas of these, so `nebe` finds `nebi` and `nebesa`.
    /// Units read without lemmas match only on the words' own forms.
    Lemma(String),
    /// Every word fitting a wildcard pattern: `?` is any one character,
    /// `*` any number (`n?bi`, `ne*e`).
    Wildcard(String),
    /// Every word at most so many edits from this one, or as many as
    /// [`TermPattern::auto_edits`] gives for its length (`vesmyr~`).
    Fuzzy(String, Option<u8>),
    /// Parts near each other: at most `distance` other words between one
    /// part and the next, in the order given when `ordered`. Parts are
    /// words, phrases, prefixes, wildcards, fuzzy words, or `Or` of them.
    Near {
        /// The parts, at least two.
        parts: Vec<FtQuery>,
        /// Most words between one part and the next.
        distance: u32,
        /// Whether the parts must come in this order.
        ordered: bool,
    },
}

/// Marks a lemma key in the index: `\u{1}nebe` files the units with a
/// word whose lemma is `nebe` (FT-07). Search forms never start with it.
pub const LEMMA_MARK: char = '\u{1}';

/// The index key of lemma `lemma` (in search form).
pub fn lemma_key(lemma: &str) -> String {
    let mut k = String::with_capacity(lemma.len() + 1);
    k.push(LEMMA_MARK);
    k.push_str(lemma);
    k
}

/// Most term sequences a [`FtQuery::Lemma`] stands for: a phrase of many
/// words with several lemmas each keeps only the first so many.
pub const MAX_LEMMA_FORMS: usize = 256;

/// Most parts a [`FtQuery::Near`] in any order may have.
pub const MAX_NEAR_PARTS: usize = 6;

/// The key of a wildcard or fuzzy word in [`Needed::patterns`] and
/// [`Lookups::patterns`].
pub fn pattern_key(query: &FtQuery) -> Option<String> {
    match query {
        FtQuery::Wildcard(text) => Some(format!("?{text}")),
        FtQuery::Fuzzy(text, edits) => Some(format!("~{edits:?}{text}")),
        _ => None,
    }
}

/// The words a snippet highlights: exact search forms, prefixes and
/// patterns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HighlightTerms {
    /// Search forms highlighted when equal.
    pub exact: BTreeSet<String>,
    /// Search forms highlighted when a word starts with them.
    pub prefixes: Vec<String>,
    /// Patterns: search forms highlighted when they fit one.
    pub patterns: Vec<TermPattern>,
}

impl HighlightTerms {
    /// Whether word `token` is highlighted: by its search form, or by one
    /// of its lemmas that a lemma search looks for.
    pub fn matches_token(&self, token: &crate::analysis::Token) -> bool {
        self.matches(&token.term)
            || token
                .lemmas
                .iter()
                .any(|l| self.exact.contains(&lemma_key(cut_term(l))))
    }

    /// Whether a word with search form `term` is highlighted.
    pub fn matches(&self, term: &str) -> bool {
        self.exact.contains(term)
            || self.prefixes.iter().any(|p| term.starts_with(p.as_str()))
            || self.patterns.iter().any(|p| p.matches(term))
    }
}

/// A piece of a unit's text around its first matching word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    /// The text.
    pub text: String,
    /// Byte ranges of the matching words in [`text`](Self::text).
    pub highlights: Vec<Range<usize>>,
    /// Whether text before the snippet was left out.
    pub cut_before: bool,
    /// Whether text after the snippet was left out.
    pub cut_after: bool,
}

/// A snippet of about `width` bytes of `unit`, around its first word that
/// `terms` match (the start of the text when none does), with every
/// matching word in it highlighted. Runs of whitespace in the text, such
/// as the indentation of the source, become one space.
pub fn snippet(unit: &UnitText, terms: &HighlightTerms, width: usize) -> Snippet {
    let (text, at) = collapse_whitespace(&unit.text);
    let text = text.as_str();
    let hits: Vec<Range<usize>> = unit
        .tokens
        .iter()
        .filter(|t| terms.matches_token(t))
        .map(|t| at[t.start]..at[t.end])
        .collect();
    let mut start = hits
        .first()
        .map_or(0, |h| h.start.saturating_sub(width / 3));
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    // Start at a word: after a space, or at the start.
    if start > 0 {
        start = text[..start]
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8());
    }
    let mut end = (start + width).min(text.len());
    while !text.is_char_boundary(end) {
        end += 1;
    }
    if end < text.len() {
        if let Some(i) = text[start..end].rfind(char::is_whitespace) {
            if i > 0 {
                end = start + i;
            }
        }
    }
    // Moving the start back to a word must not leave out the first match.
    if let Some(h) = hits.first() {
        end = end.max(h.end);
    }
    let highlights = hits
        .into_iter()
        .filter(|h| h.start >= start && h.end <= end)
        .map(|h| h.start - start..h.end - start)
        .collect();
    Snippet {
        text: text[start..end].to_owned(),
        highlights,
        cut_before: start > 0,
        cut_after: end < text.len(),
    }
}

/// `text` with every run of whitespace made one space, and leading and
/// trailing whitespace removed; and for each byte offset of `text` (and
/// its end), the offset of the same place in the result.
fn collapse_whitespace(text: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(text.len());
    let mut at = Vec::with_capacity(text.len() + 1);
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = !out.is_empty();
        } else if space {
            out.push(' ');
            space = false;
        }
        at.extend(std::iter::repeat_n(out.len(), c.len_utf8()));
        if !c.is_whitespace() {
            out.push(c);
        }
    }
    at.push(out.len());
    (out, at)
}

/// The units one part of a query matches.
pub type Matches = BTreeMap<UnitKey, Matched>;

/// A unit one part of a query matches: its number of words, and how often
/// each leaf (word, phrase or prefix) occurs in it.
#[derive(Debug, Clone, Default)]
pub struct Matched {
    words: u32,
    leaves: Vec<(usize, u32)>,
}

/// A leaf of a query: how many units it occurs in, and whether it is a
/// stop word, which does not count when ranking.
#[derive(Debug)]
pub struct Leaf {
    df: usize,
    stop: bool,
}

/// What a query looks up: the terms of its words and phrases, and the
/// search forms of each prefix, by the prefix's text.
#[derive(Debug, Default)]
pub struct Needed {
    /// The terms of the words and phrases.
    pub terms: BTreeSet<String>,
    /// The search forms of each prefix, by the prefix's text.
    pub prefixes: BTreeMap<String, Vec<String>>,
    /// The patterns of each wildcard or fuzzy word, by [`pattern_key`].
    pub patterns: BTreeMap<String, Vec<TermPattern>>,
}

impl Needed {
    /// What `query` looks up with the analyzers of `index`.
    pub fn of(index: &TextSearch, query: &FtQuery) -> Self {
        let mut out = Self::default();
        out.collect(index, query);
        out
    }

    fn collect(&mut self, index: &TextSearch, query: &FtQuery) {
        match query {
            FtQuery::Words(_) | FtQuery::Lemma(_) => {
                for seq in index.word_forms(query) {
                    let terms = phrase_terms(index.analysis(), &seq);
                    self.terms.extend(terms.into_iter().map(|(t, _)| t));
                }
            }
            FtQuery::Prefix(text) => {
                self.prefixes
                    .entry(text.clone())
                    .or_insert_with(|| index.prefix_forms(text));
            }
            FtQuery::Wildcard(_) | FtQuery::Fuzzy(..) => {
                if let Some(key) = pattern_key(query) {
                    self.patterns
                        .entry(key)
                        .or_insert_with(|| index.patterns(query));
                }
            }
            FtQuery::And(parts) | FtQuery::Or(parts) | FtQuery::Near { parts, .. } => {
                for p in parts {
                    self.collect(index, p);
                }
            }
            FtQuery::Not(inner) => self.collect(index, inner),
        }
    }
}

/// The postings of one query: each term's, and for each prefix (by its
/// text) every unit with a word starting with it, with those words'
/// positions.
#[derive(Debug)]
pub struct Lookups<T> {
    /// Each term's postings.
    pub terms: HashMap<String, T>,
    /// For each prefix, by its text, every unit with a word starting with it.
    pub prefixes: HashMap<String, Postings>,
    /// For each wildcard or fuzzy word, by [`pattern_key`], every unit
    /// with a word fitting it.
    pub patterns: HashMap<String, Postings>,
}

impl<T> Default for Lookups<T> {
    fn default() -> Self {
        Self {
            terms: HashMap::new(),
            prefixes: HashMap::new(),
            patterns: HashMap::new(),
        }
    }
}

/// One term's postings, as [`combine`] reads them: an index may decode
/// them lazily, only as far as a query needs.
pub trait TermPostings {
    /// Why reading the postings failed.
    type Error: From<TextError>;

    /// Postings of a term no unit has.
    fn empty() -> Self;

    /// How much the postings take, in any unit that orders terms by
    /// size: a phrase starts from its smallest word.
    fn size(&self) -> usize;

    /// Every unit with the term, with its positions.
    ///
    /// # Errors
    /// When the postings cannot be read.
    fn all(&self) -> std::result::Result<&Postings, Self::Error>;

    /// The units with the term that `keep` holds too, with their
    /// positions.
    ///
    /// # Errors
    /// When the postings cannot be read.
    fn within(&self, keep: &Postings) -> std::result::Result<Postings, Self::Error>;
}

/// Postings already in memory.
#[derive(Debug)]
pub struct Decoded(Postings);

impl Decoded {
    /// Wraps finished postings.
    pub fn new(postings: Postings) -> Self {
        Self(postings)
    }
}

impl TermPostings for Decoded {
    type Error = TextError;

    fn empty() -> Self {
        Self(Postings::new())
    }

    fn size(&self) -> usize {
        self.0.len()
    }

    fn all(&self) -> Result<&Postings> {
        Ok(&self.0)
    }

    fn within(&self, keep: &Postings) -> Result<Postings> {
        Ok(self.0.within(keep))
    }
}

/// The error of a prefix that matches more than [`MAX_PREFIX_TERMS`]
/// words.
pub fn too_many_prefix_terms(prefix: &str) -> TextError {
    TextError::Definition(format!(
        "`{prefix}*` matches more than {MAX_PREFIX_TERMS} words"
    ))
}

/// The error of a wildcard or fuzzy word that matches more than
/// [`MAX_PREFIX_TERMS`] words.
pub fn too_many_pattern_terms(pattern: &TermPattern) -> TextError {
    TextError::Definition(format!(
        "`{pattern}` matches more than {MAX_PREFIX_TERMS} words"
    ))
}

/// Evaluates `query` on looked-up postings, adding its leaves to
/// `leaves`.
///
/// # Errors
/// [`TextError::Definition`] when a `NOT` has no part to subtract from,
/// or reading postings fails.
pub fn combine<T: TermPostings>(
    index: &TextSearch,
    query: &FtQuery,
    lookups: &Lookups<T>,
    leaves: &mut Vec<Leaf>,
) -> std::result::Result<Matches, T::Error> {
    let none = Postings::new();
    let no_term = T::empty();
    match query {
        FtQuery::Words(_) | FtQuery::Lemma(_) => {
            // Per unit: how often the words occur, and its number of words.
            let mut units: BTreeMap<UnitKey, (u32, u32)> = BTreeMap::new();
            let mut stop = true;
            for seq in index.word_forms(query) {
                stop &= seq.len() == 1 && seq[0].1;
                let plan = phrase_terms(index.analysis(), &seq);
                let terms: Vec<&T> = plan
                    .iter()
                    .map(|(t, _)| lookups.terms.get(t).unwrap_or(&no_term))
                    .collect();
                let mut add = |unit, words, tf| units.entry(unit).or_insert((0, words)).0 += tf;
                match terms.as_slice() {
                    [word] => {
                        let word = word.all()?;
                        for (i, (unit, ps)) in word.iter().enumerate() {
                            if !ps.is_empty() {
                                add(unit, word.words(i), ps.len() as u32);
                            }
                        }
                    }
                    _ => {
                        // From the smallest word on, each word's postings
                        // only in the units of the one before.
                        let mut order: Vec<usize> = (0..terms.len()).collect();
                        order.sort_by_key(|&w| terms[w].size());
                        // A word the phrase has twice is decoded once.
                        let smallest = terms[order[0]].all()?;
                        let mut narrowed: Vec<Option<Postings>> = Vec::with_capacity(order.len());
                        for &w in &order[1..] {
                            if std::ptr::eq(terms[w], terms[order[0]]) {
                                narrowed.push(None);
                                continue;
                            }
                            let keep = narrowed.iter().rev().flatten().next().unwrap_or(smallest);
                            let p = terms[w].within(keep)?;
                            narrowed.push(Some(p));
                        }
                        let mut place = vec![0; terms.len()];
                        for (i, &w) in order.iter().enumerate() {
                            place[w] = i;
                        }
                        let lists: Vec<(&Postings, u32)> = place
                            .iter()
                            .zip(&plan)
                            .map(|(&i, &(_, offset))| {
                                let p = match i.checked_sub(1).and_then(|i| narrowed[i].as_ref()) {
                                    Some(p) => p,
                                    None => smallest,
                                };
                                (p, offset)
                            })
                            .collect();
                        phrases(&lists, add);
                    }
                }
            }
            Ok(leaf(leaves, units, stop))
        }
        FtQuery::Prefix(_) | FtQuery::Wildcard(_) | FtQuery::Fuzzy(..) => {
            let found = match (query, pattern_key(query)) {
                (FtQuery::Prefix(text), _) => lookups.prefixes.get(text),
                (_, Some(key)) => lookups.patterns.get(&key),
                _ => None,
            }
            .unwrap_or(&none);
            let units = found
                .iter()
                .enumerate()
                .map(|(i, (u, ps))| (u, (ps.len() as u32, found.words(i))))
                .collect();
            Ok(leaf(leaves, units, false))
        }
        FtQuery::Or(parts) => {
            let mut out = Matches::new();
            for p in parts {
                if matches!(p, FtQuery::Not(_)) {
                    return Err(not_alone().into());
                }
                for (u, m) in combine(index, p, lookups, leaves)? {
                    let words = m.words;
                    out.entry(u)
                        .or_insert_with(|| Matched {
                            words,
                            leaves: Vec::new(),
                        })
                        .leaves
                        .extend(m.leaves);
                }
            }
            Ok(out)
        }
        FtQuery::And(parts) => {
            let mut out: Option<Matches> = None;
            let mut excluded: BTreeSet<UnitKey> = BTreeSet::new();
            for p in parts {
                if let FtQuery::Not(inner) = p {
                    let m = combine(index, inner, lookups, leaves)?;
                    excluded.extend(m.into_keys());
                    continue;
                }
                let m = combine(index, p, lookups, leaves)?;
                out = Some(match out {
                    None => m,
                    Some(mut acc) => {
                        acc.retain(|u, _| m.contains_key(u));
                        for (u, m) in m {
                            if let Some(a) = acc.get_mut(&u) {
                                a.leaves.extend(m.leaves);
                            }
                        }
                        acc
                    }
                });
            }
            let mut out = out.ok_or_else(|| T::Error::from(not_alone()))?;
            out.retain(|u, _| !excluded.contains(u));
            Ok(out)
        }
        FtQuery::Not(_) => Err(not_alone().into()),
        FtQuery::Near {
            parts,
            distance,
            ordered,
        } => {
            if !*ordered && parts.len() > MAX_NEAR_PARTS {
                return Err(TextError::Definition(format!(
                    "NEAR in any order joins at most {MAX_NEAR_PARTS} parts"
                ))
                .into());
            }
            // From the smallest part on, each part only in the units of
            // the ones before, as a phrase reads its words.
            let mut order: Vec<usize> = (0..parts.len()).collect();
            order.sort_by_key(|&i| part_size(index, &parts[i], lookups));
            let mut lists: Vec<Spans> = vec![Spans::default(); parts.len()];
            let mut keep: Option<Postings> = None;
            for &i in &order {
                let s = spans(index, &parts[i], lookups, keep.as_ref())?;
                let mut k = Postings::with_capacity(s.len(), 0);
                for j in 0..s.len() {
                    let (u, words, _) = s.get(j);
                    k.push(u, words, &[]);
                }
                keep = Some(k);
                lists[i] = s;
            }
            let mut units = BTreeMap::new();
            if let Some((first, rest)) = lists.split_first() {
                let mut at = vec![0usize; rest.len()];
                let mut per_part: Vec<&[(u32, u32)]> = Vec::with_capacity(lists.len());
                let mut starts = Vec::new();
                'unit: for i in 0..first.len() {
                    let (unit, words, s) = first.get(i);
                    per_part.clear();
                    per_part.push(s);
                    for (j, l) in rest.iter().enumerate() {
                        at[j] = l.seek(at[j], unit);
                        if at[j] >= l.len() {
                            break 'unit;
                        }
                        let (v, _, s) = l.get(at[j]);
                        if v != unit {
                            continue 'unit;
                        }
                        per_part.push(s);
                    }
                    let tf = near_count(&per_part, *distance, *ordered, &mut starts);
                    if tf > 0 {
                        units.insert(unit, (tf, words));
                    }
                }
            }
            Ok(leaf(leaves, units, false))
        }
    }
}

/// A part's matches in each unit, in unit order: the unit's number of
/// words and the first and last position of each match, sorted, kept
/// flat as [`Postings`] keeps positions, so that a part with matches in
/// many units costs a few long vectors rather than a map entry and a
/// vector per unit.
#[derive(Debug, Clone, Default)]
struct Spans {
    units: Vec<UnitKey>,
    words: Vec<u32>,
    /// Where each unit's matches end in `spans`.
    ends: Vec<usize>,
    spans: Vec<(u32, u32)>,
}

impl Spans {
    fn len(&self) -> usize {
        self.units.len()
    }

    /// The unit at place `i`, its number of words and its matches.
    fn get(&self, i: usize) -> (UnitKey, u32, &[(u32, u32)]) {
        let from = i.checked_sub(1).map_or(0, |j| self.ends[j]);
        (
            self.units[i],
            self.words[i],
            &self.spans[from..self.ends[i]],
        )
    }

    /// Adds the matches of `unit`, which comes after every unit added
    /// before, in order; a unit without matches is left out.
    fn push(&mut self, unit: UnitKey, words: u32, spans: impl IntoIterator<Item = (u32, u32)>) {
        let before = self.spans.len();
        self.spans.extend(spans);
        if self.spans.len() > before {
            self.units.push(unit);
            self.words.push(words);
            self.ends.push(self.spans.len());
        }
    }

    /// The place of the first unit at or after `unit`, from place `from`
    /// on, as [`Postings::seek`] finds it.
    fn seek(&self, from: usize, unit: UnitKey) -> usize {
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

    /// The matches of both, each unit's sorted and without repeats.
    fn union(self, other: Spans) -> Spans {
        if self.units.is_empty() {
            return other;
        }
        if other.units.is_empty() {
            return self;
        }
        let mut out = Spans::default();
        let (mut i, mut j) = (0, 0);
        let mut merged = Vec::new();
        while i < self.len() || j < other.len() {
            let a = (i < self.len()).then(|| self.get(i));
            let b = (j < other.len()).then(|| other.get(j));
            match (a, b) {
                (Some(a), Some(b)) if a.0 == b.0 => {
                    merged.clear();
                    merged.extend_from_slice(a.2);
                    merged.extend_from_slice(b.2);
                    merged.sort_unstable();
                    merged.dedup();
                    out.push(a.0, a.1, merged.iter().copied());
                    i += 1;
                    j += 1;
                }
                (Some(a), Some(b)) if b.0 < a.0 => {
                    out.push(b.0, b.1, b.2.iter().copied());
                    j += 1;
                }
                (Some(a), _) => {
                    out.push(a.0, a.1, a.2.iter().copied());
                    i += 1;
                }
                (None, Some(b)) => {
                    out.push(b.0, b.1, b.2.iter().copied());
                    j += 1;
                }
                (None, None) => break,
            }
        }
        out
    }
}

/// About how much reading `part` of a [`FtQuery::Near`] takes, to read
/// the smallest part first.
fn part_size<T: TermPostings>(index: &TextSearch, part: &FtQuery, lookups: &Lookups<T>) -> usize {
    match part {
        FtQuery::Words(_) | FtQuery::Lemma(_) => index
            .word_forms(part)
            .iter()
            .map(|seq| {
                phrase_terms(index.analysis(), seq)
                    .iter()
                    .map(|(t, _)| lookups.terms.get(t).map_or(0, TermPostings::size))
                    .min()
                    .unwrap_or(0)
            })
            .sum(),
        FtQuery::Prefix(text) => lookups.prefixes.get(text).map_or(0, Postings::len),
        FtQuery::Wildcard(_) | FtQuery::Fuzzy(..) => pattern_key(part)
            .and_then(|k| lookups.patterns.get(&k))
            .map_or(0, Postings::len),
        FtQuery::Or(parts) => parts.iter().map(|p| part_size(index, p, lookups)).sum(),
        _ => usize::MAX,
    }
}

/// The matches of `part` of a [`FtQuery::Near`] with their positions,
/// only in the units of `keep` when given.
fn spans<T: TermPostings>(
    index: &TextSearch,
    part: &FtQuery,
    lookups: &Lookups<T>,
    keep: Option<&Postings>,
) -> std::result::Result<Spans, T::Error> {
    // Each position of `p` starts a match `last` words long, less one.
    let of_postings = |p: &Postings, last: u32| {
        let mut out = Spans::default();
        let mut within = keep.map(Within::new);
        for (i, (u, ps)) in p.iter().enumerate() {
            if within.as_mut().is_some_and(|w| !w.has(u)) {
                continue;
            }
            out.push(
                u,
                p.words(i),
                ps.iter().map(|&x| (x, x.saturating_add(last))),
            );
        }
        out
    };
    let mut out = Spans::default();
    match part {
        FtQuery::Words(_) | FtQuery::Lemma(_) => {
            let no_term = T::empty();
            for seq in index.word_forms(part) {
                let plan = phrase_terms(index.analysis(), &seq);
                let mut terms: Vec<Cow<'_, Postings>> = Vec::with_capacity(plan.len());
                for (t, _) in &plan {
                    let t = lookups.terms.get(t).unwrap_or(&no_term);
                    terms.push(match keep {
                        Some(k) => Cow::Owned(t.within(k)?),
                        None => Cow::Borrowed(t.all()?),
                    });
                }
                let terms: Vec<&Postings> = terms.iter().map(AsRef::as_ref).collect();
                let Some((head, rest)) = terms.split_first() else {
                    continue;
                };
                // The phrase's last word, from its first.
                let n = u32::try_from(seq.len().saturating_sub(1)).unwrap_or(u32::MAX);
                if rest.is_empty() {
                    out = out.union(of_postings(head, n));
                    continue;
                }
                let mut at = vec![0usize; rest.len()];
                let mut found = Spans::default();
                'unit: for (i, (u, ps)) in head.iter().enumerate() {
                    let mut others = Vec::with_capacity(rest.len());
                    for (j, list) in rest.iter().enumerate() {
                        at[j] = list.seek(at[j], u);
                        match list.get(at[j]) {
                            Some((v, qs)) if v == u => others.push(qs),
                            _ => continue 'unit,
                        }
                    }
                    found.push(
                        u,
                        head.words(i),
                        ps.iter()
                            .filter(|&&p| {
                                others.iter().zip(&plan[1..]).all(|(qs, &(_, d))| {
                                    qs.binary_search(&p.saturating_add(d)).is_ok()
                                })
                            })
                            .map(|&p| (p, p.saturating_add(n))),
                    );
                }
                out = out.union(found);
            }
        }
        FtQuery::Prefix(text) => {
            if let Some(p) = lookups.prefixes.get(text) {
                out = of_postings(p, 0);
            }
        }
        FtQuery::Wildcard(_) | FtQuery::Fuzzy(..) => {
            if let Some(p) = pattern_key(part).and_then(|k| lookups.patterns.get(&k)) {
                out = of_postings(p, 0);
            }
        }
        FtQuery::Or(parts) => {
            for p in parts {
                out = out.union(spans(index, p, lookups, keep)?);
            }
        }
        _ => {
            return Err(TextError::Definition(
                "NEAR joins words, phrases, prefixes, wildcards and fuzzy words, or OR of them"
                    .into(),
            )
            .into());
        }
    }
    Ok(out)
}

/// How many matches of the first part (in text order, or of any part
/// when not `ordered`) start a run of every part, each at most `distance`
/// words after the one before.
fn near_count(parts: &[&[(u32, u32)]], distance: u32, ordered: bool, starts: &mut Vec<u32>) -> u32 {
    let chains = |order: &[usize], starts: &mut Vec<u32>| {
        let first = parts[order[0]];
        for &(start, end) in first {
            let mut end = end;
            let mut ok = true;
            for &k in &order[1..] {
                let list = parts[k];
                let i = list.partition_point(|s| s.0 <= end);
                match list.get(i) {
                    Some(&(s, e)) if s - end - 1 <= distance => end = e,
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                starts.push(start);
            }
        }
    };
    starts.clear();
    let mut order: Vec<usize> = (0..parts.len()).collect();
    if ordered {
        chains(&order, starts);
    } else {
        // Every order of the parts (Heap's algorithm).
        let n = order.len();
        let mut c = vec![0usize; n];
        chains(&order, starts);
        let mut i = 1;
        while i < n {
            if c[i] < i {
                if i % 2 == 0 {
                    order.swap(0, i);
                } else {
                    order.swap(c[i], i);
                }
                chains(&order, starts);
                c[i] += 1;
                i = 1;
            } else {
                c[i] = 0;
                i += 1;
            }
        }
    }
    starts.sort_unstable();
    starts.dedup();
    u32::try_from(starts.len()).unwrap_or(u32::MAX)
}

/// Scores the units `found` by BM25 among `n` units of `words` words in
/// all: best first, ties in unit order.
pub fn rank(found: Matches, leaves: &[Leaf], n: u64, words: u64) -> Vec<(UnitKey, f64)> {
    let n = n.max(1) as f64;
    let avgdl = (words as f64 / n).max(1.0);
    let idf: Vec<f64> = leaves
        .iter()
        .map(|l| {
            let df = l.df as f64;
            (1.0 + (n - df + 0.5) / (df + 0.5)).ln()
        })
        .collect();
    let mut out = Vec::with_capacity(found.len());
    for (unit, m) in found {
        let dl = f64::from(m.words);
        let mut score = 0.0;
        for (leaf, tf) in m.leaves {
            if leaves[leaf].stop {
                continue;
            }
            let tf = f64::from(tf);
            score += idf[leaf] * tf * (K1 + 1.0) / (tf + K1 * (1.0 - B + B * dl / avgdl));
        }
        out.push((unit, score));
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// The best `n` of the units `ranked` (best first, ties in unit order) in
/// documents that `rank` gives a place, ties in the order of those places
/// and then in unit order: the ones that sorting every such unit so and
/// taking the first `n` would give, found by looking only at the units
/// down to the `n`th one's score.
pub fn best_by<K: Ord>(
    ranked: Vec<(UnitKey, f64)>,
    n: usize,
    rank: impl Fn(u64) -> Option<K>,
) -> Vec<(UnitKey, f64)> {
    let mut out: Vec<(K, UnitKey, f64)> = Vec::new();
    if n == 0 {
        return Vec::new();
    }
    let mut last: Option<f64> = None;
    for (unit, score) in ranked {
        if last.is_some_and(|l| score.total_cmp(&l).is_ne()) {
            break;
        }
        let Some(place) = rank(unit.0) else {
            continue;
        };
        out.push((place, unit, score));
        if out.len() == n {
            last = Some(score);
        }
    }
    out.sort_by(|a, b| {
        b.2.total_cmp(&a.2)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    out.truncate(n);
    out.into_iter()
        .map(|(_, unit, score)| (unit, score))
        .collect()
}

fn not_alone() -> TextError {
    TextError::Definition("NOT needs a part to subtract from, joined with AND".into())
}

/// Registers a leaf matching `units` (each with how often the leaf occurs
/// in it and its number of words) and returns its matches.
fn leaf(leaves: &mut Vec<Leaf>, units: BTreeMap<UnitKey, (u32, u32)>, stop: bool) -> Matches {
    let i = leaves.len();
    leaves.push(Leaf {
        df: units.len(),
        stop,
    });
    units
        .into_iter()
        .map(|(u, (tf, words))| {
            let m = Matched {
                words,
                leaves: vec![(i, tf)],
            };
            (u, m)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    type SpanMap = BTreeMap<UnitKey, BTreeSet<(u32, u32)>>;

    fn flat(m: &SpanMap) -> Spans {
        let mut s = Spans::default();
        for (&u, spans) in m {
            s.push(u, u.1 + 10, spans.iter().copied());
        }
        s
    }

    fn unflat(s: &Spans) -> SpanMap {
        (0..s.len())
            .map(|i| {
                let (u, words, spans) = s.get(i);
                assert_eq!(words, u.1 + 10);
                (u, spans.iter().copied().collect())
            })
            .collect()
    }

    proptest::proptest! {
        /// Flat spans join as maps of sets do, and seek finds the first
        /// unit at or after the one asked.
        #[test]
        fn spans_join_and_seek_as_maps_do(
            a in proptest::collection::btree_map(
                (0u64..6, 0u32..4),
                proptest::collection::btree_set((0u32..9, 0u32..9), 1..4),
                0..12,
            ),
            b in proptest::collection::btree_map(
                (0u64..6, 0u32..4),
                proptest::collection::btree_set((0u32..9, 0u32..9), 1..4),
                0..12,
            ),
            from in 0usize..12,
            unit in (0u64..7, 0u32..5),
        ) {
            let mut want = a.clone();
            for (u, s) in &b {
                want.entry(*u).or_default().extend(s);
            }
            let joined = flat(&a).union(flat(&b));
            proptest::prop_assert_eq!(unflat(&joined), want);
            let at = joined.seek(from.min(joined.len()), unit);
            let units: Vec<UnitKey> = (0..joined.len()).map(|i| joined.get(i).0).collect();
            let first = from.min(units.len());
            let expected = first + units[first..].iter().take_while(|u| **u < unit).count();
            proptest::prop_assert_eq!(at, expected);
        }
    }

    proptest::proptest! {
        /// The best units by another document order are those sorting
        /// every unit of a known document in that order would put first.
        #[test]
        fn best_by_another_order_matches_sorting_everything(
            units in proptest::collection::btree_map((0u64..12, 0u32..5), 0u8..4, 0..40),
            n in 0usize..12,
        ) {
            // Documents 3, 6 and 9 are unknown; the others sort backwards.
            let rank = |doc: u64| (doc % 3 != 0 || doc == 0).then_some(u64::MAX - doc);
            let mut ranked: Vec<(UnitKey, f64)> =
                units.iter().map(|(&u, &s)| (u, f64::from(s))).collect();
            ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            let mut want: Vec<(UnitKey, f64)> =
                ranked.iter().copied().filter(|(u, _)| rank(u.0).is_some()).collect();
            want.sort_by(|a, b| {
                b.1.total_cmp(&a.1)
                    .then_with(|| rank(a.0.0).cmp(&rank(b.0.0)))
                    .then_with(|| a.0.cmp(&b.0))
            });
            want.truncate(n);
            proptest::prop_assert_eq!(best_by(ranked, n, rank), want);
        }
    }

    /// Common words of Czech (`a`, `k`, `tomu`), English (`the`) and
    /// Latin (`et`), and words common in none.
    const PAIR_WORDS: [&str; 7] = ["a", "k", "tomu", "the", "et", "pes", "les"];

    /// A unit of `words`, read by the analyzer of `language`.
    fn unit_of(words: &[&str], language: Language) -> UnitText {
        let text = words.join(" ");
        let a = crate::analysis::Analyzer::new(language);
        UnitText {
            tokens: a.analyze(&text),
            text,
            marks: Vec::new(),
        }
    }

    /// The units where some search form of `phrase` occurs, word after
    /// word, checking every position.
    fn units_with_phrase(index: &TextSearch, units: &[UnitText], phrase: &str) -> Vec<usize> {
        let forms = index.forms(phrase);
        (0..units.len())
            .filter(|&i| {
                let ts = &units[i].tokens;
                forms.iter().any(|seq| {
                    ts.iter().any(|t| {
                        seq.iter().enumerate().all(|(j, (term, _))| {
                            ts.iter().any(|u| {
                                u.position == t.position + j as u32 && cut_term(&u.term) == term
                            })
                        })
                    })
                })
            })
            .collect()
    }

    proptest::proptest! {
        /// A phrase found through pair terms of common words is found
        /// exactly where its words occur one after the other, whatever
        /// the languages of the text.
        #[test]
        fn phrases_with_pairs_match_a_check_of_every_position(
            units in proptest::collection::vec(
                (proptest::collection::vec(0..PAIR_WORDS.len(), 0..12), 0..Language::ALL.len()),
                1..8,
            ),
            phrase in proptest::collection::vec(0..PAIR_WORDS.len(), 1..5),
        ) {
            let index = TextSearch::new(FullTextDef::elements("e"));
            let units: Vec<UnitText> = units
                .iter()
                .map(|(ws, l)| {
                    let ws: Vec<&str> = ws.iter().map(|&w| PAIR_WORDS[w]).collect();
                    unit_of(&ws, Language::ALL[*l])
                })
                .collect();
            let phrase: Vec<&str> = phrase.iter().map(|&w| PAIR_WORDS[w]).collect();
            let phrase = phrase.join(" ");
            let mut got: Vec<usize> = index
                .search_units(&units, &FtQuery::Words(phrase.clone()))
                .unwrap()
                .into_iter()
                .map(|(i, _)| i)
                .collect();
            got.sort_unstable();
            proptest::prop_assert_eq!(got, units_with_phrase(&index, &units, &phrase));
        }
    }

    #[test]
    fn pairs_of_common_words_count_each_occurrence() {
        let index = TextSearch::new(FullTextDef::elements("e"));
        let units = [
            unit_of(&["a", "a", "a", "pes"], Language::Czech),
            unit_of(&["a", "a", "les", "pes"], Language::Czech),
        ];
        let found = index
            .search_units(&units, &FtQuery::Words("a a".into()))
            .unwrap();
        // Twice in the first unit, once in the second, at equal length.
        assert_eq!(found.iter().map(|f| f.0).collect::<Vec<_>>(), [0, 1]);
        assert!(found[0].1 > found[1].1);
    }

    #[test]
    fn a_pair_of_common_words_spans_both_in_near() {
        let index = TextSearch::new(FullTextDef::elements("e"));
        let units = [
            unit_of(&["k", "tomu", "pes"], Language::Czech),
            unit_of(&["k", "tomu", "les", "pes"], Language::Czech),
        ];
        let near = |distance| FtQuery::Near {
            parts: vec![
                FtQuery::Words("k tomu".into()),
                FtQuery::Words("pes".into()),
            ],
            distance,
            ordered: true,
        };
        let found = |q| -> Vec<usize> {
            index
                .search_units(&units, &q)
                .unwrap()
                .into_iter()
                .map(|f| f.0)
                .collect()
        };
        assert_eq!(found(near(0)), [0]);
        let mut both = found(near(1));
        both.sort_unstable();
        assert_eq!(both, [0, 1]);
    }

    #[test]
    fn pair_terms_sort_before_every_word() {
        let config = AnalysisConfig::default();
        let seq = |ws: &[&str]| -> Vec<(String, bool)> {
            ws.iter().map(|w| ((*w).to_owned(), false)).collect()
        };
        let terms = phrase_terms(&config, &seq(&["pes", "a", "a", "les"]));
        assert_eq!(terms.len(), 3);
        assert_eq!(terms[0], ("pes".to_owned(), 0));
        assert_eq!(terms[2], ("les".to_owned(), 3));
        assert!(terms[1].0.as_str() < KEYS_END && terms[1].1 == 1);
        assert_eq!(past_keys(&terms[1].0), KEYS_END);
        assert_eq!(past_keys(""), KEYS_END);
        assert_eq!(past_keys("a"), "a");
    }

    #[test]
    fn long_terms_are_cut_on_a_character_boundary() {
        let t = "č".repeat(80);
        let c = cut_term(&t);
        assert!(c.len() <= MAX_TERM && c.len() >= MAX_TERM - 1);
        assert!(t.starts_with(c));
    }

    #[test]
    fn snippets_start_at_a_word_and_highlight_matches() {
        let a = crate::analysis::Analyzer::new(Language::English);
        let text = "one two three four five six seven eight nine ten eleven twelve";
        let unit = UnitText {
            text: text.into(),
            tokens: a.analyze(text),
            marks: Vec::new(),
        };
        let mut terms = HighlightTerms::default();
        terms.exact.insert("nine".into());
        let s = snippet(&unit, &terms, 24);
        assert!(s.cut_before && s.cut_after);
        assert_eq!(s.highlights.len(), 1);
        assert_eq!(&s.text[s.highlights[0].clone()], "nine");
        assert!(!s.text.starts_with(' '));
    }

    #[test]
    fn snippets_collapse_whitespace() {
        let a = crate::analysis::Analyzer::new(Language::Czech);
        let text = "\n\t\t (měsíc,\n\t\t\t hvězda) \n\t vychází\n";
        let unit = UnitText {
            text: text.into(),
            tokens: a.analyze(text),
            marks: Vec::new(),
        };
        let mut terms = HighlightTerms::default();
        terms.exact.insert("hvezda".into());
        let s = snippet(&unit, &terms, 100);
        assert_eq!(s.text, "(měsíc, hvězda) vychází");
        assert_eq!(&s.text[s.highlights[0].clone()], "hvězda");
        assert_eq!(s.highlights.len(), 1);
        assert!(!s.cut_before && !s.cut_after);
    }

    proptest::proptest! {
        #[test]
        fn snippets_never_split_a_character(
            words in proptest::collection::vec("[a-zčřžě\u{3000}\u{a0} ]{0,8}", 0..30),
            pick in 0usize..30,
            width in 0usize..60,
        ) {
            let text = words.join(" ");
            let a = crate::analysis::Analyzer::new(Language::Czech);
            let unit = UnitText { tokens: a.analyze(&text), text, marks: Vec::new() };
            let mut terms = HighlightTerms::default();
            if let Some(t) = unit.tokens.get(pick) {
                terms.exact.insert(t.term.clone());
            }
            let s = snippet(&unit, &terms, width);
            let collapsed = unit.text.split_whitespace().collect::<Vec<_>>().join(" ");
            proptest::prop_assert!(collapsed.contains(&s.text));
            for h in &s.highlights {
                let word = s.text.get(h.clone());
                proptest::prop_assert!(word.is_some_and(|w| !w.is_empty() && !w.contains(char::is_whitespace)));
            }
        }
    }
}
