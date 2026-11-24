//! Matching for W3C XQuery and XPath Full Text 3.0 (FT-06): the
//! *AllMatches* model of the specification's formal semantics
//! (section 4).
//!
//! A full-text selection is evaluated against the tokens of one item's
//! text ([`SearchText`]) and gives an [`AllMatches`]: every way the
//! selection matches. A match is a set of *string matches*, each a span of
//! tokens that must be in the text (an include) or must not (an
//! exclude, made by `ftnot`). `contains text` is true when some match has
//! no exclude. Positional filters (`window`, `distance`, `ordered`, …)
//! keep or drop matches by where their includes are.
//!
//! The host (`urdr-xq-exec`) evaluates the expressions inside a
//! selection first, so a [`Selection`] here holds only values. This
//! module follows the formal semantics function by function; their names
//! are given in the comments.
//!
//! Combining matches can multiply their number (`ftand` takes every pair,
//! `ftnot` and `occurs` every combination), so an evaluation stops with
//! [`XqftError::TooManyMatches`] past [`MAX_MATCHES`].

mod key;
mod text;
mod thesaurus;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

pub use key::{Wildcard, query_key, stem, surface_key, text_key};
pub use text::{SearchText, SearchToken, TextBuilder, query_tokens};
pub use thesaurus::{Synonym, Thesaurus};

/// The most matches one evaluation step may produce.
pub const MAX_MATCHES: usize = 100_000;

/// Why an evaluation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XqftError {
    /// An error with a W3C code (`FTDY0017`, `XPST0003`, `FTDY0020`).
    Code(&'static str, String),
    /// Combining matches would make more than [`MAX_MATCHES`].
    TooManyMatches,
}

impl fmt::Display for XqftError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Code(code, m) => write!(f, "{code}: {m}"),
            Self::TooManyMatches => write!(
                f,
                "the full-text selection has more than {MAX_MATCHES} ways to match"
            ),
        }
    }
}

impl std::error::Error for XqftError {}

type R<T> = Result<T, XqftError>;

/// The case option.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Case {
    /// `case insensitive`, the default.
    #[default]
    Insensitive,
    /// `case sensitive`.
    Sensitive,
    /// `lowercase`: the text must be in lower case.
    Lowercase,
    /// `uppercase`: the text must be in upper case.
    Uppercase,
}

/// One thesaurus with how to follow it.
#[derive(Debug, Clone)]
pub struct ThesaurusRef {
    /// The thesaurus.
    pub thesaurus: Arc<Thesaurus>,
    /// The relationship to follow (any, if `None`).
    pub relationship: Option<String>,
    /// Depths to take terms from.
    pub min_levels: u64,
    /// Depths to take terms from.
    pub max_levels: u64,
}

/// The match options in effect.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// The case option.
    pub case: Case,
    /// `diacritics sensitive`.
    pub diacritics_sensitive: bool,
    /// `stemming`.
    pub stemming: bool,
    /// `wildcards`.
    pub wildcards: bool,
    /// `language`.
    pub language: Option<String>,
    /// The thesauri (`None`: no thesaurus).
    pub thesauri: Option<Arc<Vec<ThesaurusRef>>>,
    /// The stop words, in their case-folded form (`None`: no stop words).
    pub stop_words: Option<Arc<HashSet<String>>>,
}

/// Match options written on a selection: those given replace the ones in
/// effect, group by group.
#[derive(Debug, Clone, Default)]
pub struct OptionsPatch {
    /// The case option.
    pub case: Option<Case>,
    /// The diacritics option.
    pub diacritics_sensitive: Option<bool>,
    /// The stemming option.
    pub stemming: Option<bool>,
    /// The wildcards option.
    pub wildcards: Option<bool>,
    /// The language option.
    pub language: Option<String>,
    /// The thesaurus option (`Some(None)`: `no thesaurus`).
    pub thesauri: Option<Option<Arc<Vec<ThesaurusRef>>>>,
    /// The stop-word option (`Some(None)`: `no stop words`).
    pub stop_words: Option<Option<Arc<HashSet<String>>>>,
}

impl Options {
    /// The options with `patch` applied (`fts:replaceMatchOptions`).
    #[must_use]
    pub fn patched(&self, patch: &OptionsPatch) -> Options {
        Options {
            case: patch.case.unwrap_or(self.case),
            diacritics_sensitive: patch
                .diacritics_sensitive
                .unwrap_or(self.diacritics_sensitive),
            stemming: patch.stemming.unwrap_or(self.stemming),
            wildcards: patch.wildcards.unwrap_or(self.wildcards),
            language: patch.language.clone().or_else(|| self.language.clone()),
            thesauri: match &patch.thesauri {
                Some(t) => t.clone(),
                None => self.thesauri.clone(),
            },
            stop_words: match &patch.stop_words {
                Some(s) => s.clone(),
                None => self.stop_words.clone(),
            },
        }
    }
}

/// How the words of an `FTWords` combine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnyAll {
    /// `any`.
    Any,
    /// `any word`.
    AnyWord,
    /// `all`.
    All,
    /// `all words`.
    AllWords,
    /// `phrase`.
    Phrase,
}

/// A range of counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Range {
    /// `exactly n`.
    Exactly(i64),
    /// `at least n`.
    AtLeast(i64),
    /// `at most n`.
    AtMost(i64),
    /// `from m to n`.
    FromTo(i64, i64),
}

impl Range {
    fn contains(self, d: i64) -> bool {
        match self {
            Range::Exactly(n) => d == n,
            Range::AtLeast(n) => d >= n,
            Range::AtMost(n) => d <= n,
            Range::FromTo(m, n) => d >= m && d <= n,
        }
    }
}

/// The unit of `window` and `distance`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// Words.
    Words,
    /// Sentences.
    Sentences,
    /// Paragraphs.
    Paragraphs,
}

/// Where a match must be in the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content {
    /// `at start`.
    AtStart,
    /// `at end`.
    AtEnd,
    /// `entire content`.
    EntireContent,
}

/// A positional filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    /// `ordered`.
    Ordered,
    /// `window n unit`.
    Window(i64, Unit),
    /// `distance range unit`.
    Distance(Range, Unit),
    /// `same sentence` (`true`, `false`) or `different` …;
    /// `paragraph` when the second value is `true`.
    Scope {
        /// `same` rather than `different`.
        same: bool,
        /// `paragraph` rather than `sentence`.
        paragraph: bool,
    },
    /// `at start`, `at end`, `entire content`.
    Content(Content),
}

/// A full-text selection with its expressions evaluated.
#[derive(Debug, Clone)]
pub enum Selection {
    /// Words or phrases (`FTWords`), with `occurs … times`.
    Words {
        /// The strings.
        items: Vec<String>,
        /// How they combine.
        anyall: AnyAll,
        /// `occurs … times`.
        times: Option<Range>,
    },
    /// `ftand`.
    And(Vec<Selection>),
    /// `ftor`.
    Or(Vec<Selection>),
    /// `not in`.
    MildNot(Box<Selection>, Box<Selection>),
    /// `ftnot`.
    Not(Box<Selection>),
    /// A selection with match options.
    WithOptions(Box<Selection>, OptionsPatch),
    /// A selection with positional filters, applied in order.
    Filtered(Box<Selection>, Vec<Filter>),
}

/// Where a string match is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TokenInfo {
    /// First token position.
    pub start_pos: i64,
    /// Last token position.
    pub end_pos: i64,
    /// Sentence of the first token.
    pub start_sent: i64,
    /// Sentence of the last token.
    pub end_sent: i64,
    /// Paragraph of the first token.
    pub start_para: i64,
    /// Paragraph of the last token.
    pub end_para: i64,
}

/// A span of tokens that must be in the text (include) or not (exclude).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StringMatch {
    /// An include rather than an exclude.
    pub include: bool,
    /// The query position: which query words it matched.
    pub query_pos: i64,
    /// Its tokens are consecutive.
    pub contiguous: bool,
    /// Where it is.
    pub info: TokenInfo,
}

/// One way a selection matches.
pub type Match = Vec<StringMatch>;

/// Every way a selection matches.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AllMatches {
    /// The number of query tokens used so far (`stokenNum`).
    pub stoken_num: i64,
    /// The matches.
    pub matches: Vec<Match>,
}

impl AllMatches {
    /// Whether some match has no exclude: the result of `contains text`.
    #[must_use]
    pub fn is_true(&self) -> bool {
        self.matches.iter().any(|m| m.iter().all(|s| s.include))
    }
}

fn check(n: usize) -> R<()> {
    if n > MAX_MATCHES {
        Err(XqftError::TooManyMatches)
    } else {
        Ok(())
    }
}

/// The keys of a text's tokens under some options.
type Keys = Arc<Vec<String>>;

/// The options keys depend on: case, diacritics, stemming and language.
type KeysId = (u8, bool, bool, Option<String>);

/// Evaluates selections against one text, caching the keys of its
/// tokens per set of options.
#[derive(Debug)]
pub struct Evaluator<'t> {
    text: &'t SearchText,
    keys: RefCell<HashMap<KeysId, Keys>>,
    /// Surface forms (no stemming) for wildcard matching.
    surfaces: RefCell<HashMap<(u8, bool), Keys>>,
}

fn case_code(c: Case) -> u8 {
    match c {
        Case::Insensitive => 0,
        _ => 1,
    }
}

impl<'t> Evaluator<'t> {
    /// An evaluator over `text`.
    #[must_use]
    pub fn new(text: &'t SearchText) -> Self {
        Evaluator {
            text,
            keys: RefCell::new(HashMap::new()),
            surfaces: RefCell::new(HashMap::new()),
        }
    }

    /// Whether `selection` matches the text under `options`
    /// (`fts:FTContainsExpr` for one item).
    ///
    /// # Errors
    /// As [`Evaluator::evaluate`].
    pub fn contains(&self, selection: &Selection, options: &Options) -> R<bool> {
        Ok(self.evaluate(selection, options, 0)?.is_true())
    }

    fn text_keys(&self, o: &Options) -> Arc<Vec<String>> {
        let k = (
            case_code(o.case),
            o.diacritics_sensitive,
            o.stemming,
            o.stemming.then(|| o.language.clone()).flatten(),
        );
        self.keys
            .borrow_mut()
            .entry(k)
            .or_insert_with(|| {
                Arc::new(
                    self.text
                        .tokens
                        .iter()
                        .map(|t| text_key(&t.text, o))
                        .collect(),
                )
            })
            .clone()
    }

    fn surface_keys(&self, o: &Options) -> Arc<Vec<String>> {
        let case = if o.case == Case::Insensitive {
            Case::Insensitive
        } else {
            Case::Sensitive
        };
        let k = (case_code(o.case), o.diacritics_sensitive);
        self.surfaces
            .borrow_mut()
            .entry(k)
            .or_insert_with(|| {
                Arc::new(
                    self.text
                        .tokens
                        .iter()
                        .map(|t| surface_key(&t.text, case, o.diacritics_sensitive))
                        .collect(),
                )
            })
            .clone()
    }

    /// Evaluates `selection` (`fts:evaluate`) with query positions
    /// counted from `query_num`.
    ///
    /// # Errors
    /// `FTDY0017` for `not in` with `ftnot` inside, `XPST0003` for
    /// `occurs` around `ftnot`, `FTDY0020` for a wrong wildcard, or too
    /// many matches.
    pub fn evaluate(&self, s: &Selection, o: &Options, query_num: i64) -> R<AllMatches> {
        match s {
            Selection::WithOptions(inner, patch) => {
                self.evaluate(inner, &o.patched(patch), query_num)
            }
            Selection::Words {
                items,
                anyall,
                times,
            } => {
                let m = self.words(items, *anyall, o, query_num + 1)?;
                match times {
                    Some(r) => times_filter(m, *r),
                    None => Ok(m),
                }
            }
            Selection::And(ops) | Selection::Or(ops) => {
                let and = matches!(s, Selection::And(_));
                let mut iter = ops.iter();
                let Some(first) = iter.next() else {
                    return Ok(AllMatches::default());
                };
                let mut acc = self.evaluate(first, o, query_num)?;
                for op in iter {
                    let right = self.evaluate(op, o, acc.stoken_num)?;
                    acc = if and {
                        ft_and(acc, right)?
                    } else {
                        ft_or(acc, right)
                    };
                }
                Ok(acc)
            }
            Selection::Not(inner) => ft_unary_not(self.evaluate(inner, o, query_num)?),
            Selection::MildNot(a, b) => {
                let left = self.evaluate(a, o, query_num)?;
                let right = self.evaluate(b, o, left.stoken_num)?;
                ft_mild_not(left, right)
            }
            Selection::Filtered(inner, filters) => {
                let mut m = self.evaluate(inner, o, query_num)?;
                // `ordered` compares the query positions of the includes,
                // which `window` and `distance` join into one; it applies
                // before them, as the Full Text 3.0 test suite expects
                // (`"three" ftand "one" window 3 words ordered` is false).
                let (ordered, rest): (Vec<Filter>, Vec<Filter>) =
                    filters.iter().partition(|f| matches!(f, Filter::Ordered));
                for f in ordered.into_iter().chain(rest) {
                    m = self.filter(m, f)?;
                }
                Ok(m)
            }
        }
    }

    fn filter(&self, m: AllMatches, f: Filter) -> R<AllMatches> {
        Ok(match f {
            Filter::Ordered => ft_order(m),
            Filter::Window(n, unit) => ft_window(m, n, unit)?,
            Filter::Distance(r, unit) => ft_distance(m, r, unit),
            Filter::Scope { same, paragraph } => ft_scope(m, same, paragraph),
            Filter::Content(c) => self.content(m, c),
        })
    }

    /// `fts:ApplyFTWords`.
    fn words(&self, items: &[String], anyall: AnyAll, o: &Options, qpos: i64) -> R<AllMatches> {
        let tokenized: Vec<Vec<String>> =
            items.iter().map(|i| query_tokens(i, o.wildcards)).collect();
        match anyall {
            AnyAll::Any => self.words_any(&tokenized, o, qpos),
            AnyAll::All => self.words_all(&tokenized, o, qpos),
            AnyAll::Phrase => {
                let all: Vec<String> = tokenized.into_iter().flatten().collect();
                if all.is_empty() {
                    return Ok(AllMatches::default());
                }
                self.phrase(&all, o, qpos)
            }
            AnyAll::AnyWord | AnyAll::AllWords => {
                let all: Vec<String> = tokenized.into_iter().flatten().collect();
                if all.is_empty() {
                    return Ok(AllMatches::default());
                }
                let mut acc: Option<AllMatches> = None;
                for (i, t) in all.iter().enumerate() {
                    let q = qpos + i64::try_from(i).unwrap_or(i64::MAX);
                    let m = self.phrase(std::slice::from_ref(t), o, q)?;
                    acc = Some(match acc {
                        None => m,
                        Some(a) if anyall == AnyAll::AnyWord => ft_or(a, m),
                        Some(a) => ft_and(a, m)?,
                    });
                }
                Ok(acc.unwrap_or_default())
            }
        }
    }

    /// `fts:ApplyFTWordsAny`.
    fn words_any(&self, items: &[Vec<String>], o: &Options, mut qpos: i64) -> R<AllMatches> {
        let mut acc: Option<AllMatches> = None;
        for item in items {
            let m = if item.is_empty() {
                AllMatches::default()
            } else {
                self.phrase(item, o, qpos)?
            };
            if let Some(max) = max_query_pos(&m) {
                qpos = max + 1;
            }
            acc = Some(match acc {
                None => m,
                Some(a) => ft_or(a, m),
            });
        }
        Ok(acc.unwrap_or_default())
    }

    /// `fts:ApplyFTWordsAll`.
    fn words_all(&self, items: &[Vec<String>], o: &Options, mut qpos: i64) -> R<AllMatches> {
        let mut acc: Option<AllMatches> = None;
        for item in items {
            let m = if item.is_empty() {
                AllMatches::default()
            } else {
                self.phrase(item, o, qpos)?
            };
            if let Some(max) = max_query_pos(&m) {
                qpos = max + 1;
            }
            acc = Some(match acc {
                None => m,
                Some(a) => ft_and(a, m)?,
            });
        }
        Ok(acc.unwrap_or_default())
    }

    /// `fts:applyQueryTokensAsPhrase`: the thesaurus first, then the
    /// tokens as one phrase.
    fn phrase(&self, tokens: &[String], o: &Options, qpos: i64) -> R<AllMatches> {
        if let Some(thesauri) = &o.thesauri {
            let phrase = tokens.join(" ");
            let mut alternatives = vec![tokens.to_vec()];
            for t in thesauri.iter() {
                for term in t.thesaurus.lookup(
                    &phrase,
                    t.relationship.as_deref(),
                    t.min_levels,
                    t.max_levels,
                ) {
                    let words = query_tokens(&term, false);
                    if !words.is_empty() && !alternatives.contains(&words) {
                        alternatives.push(words);
                    }
                }
            }
            let plain = Options {
                thesauri: None,
                ..o.clone()
            };
            return self.words_any(&alternatives, &plain, qpos);
        }
        let infos = self.match_token_infos(tokens, o)?;
        Ok(AllMatches {
            stoken_num: qpos,
            matches: infos
                .into_iter()
                .map(|info| {
                    vec![StringMatch {
                        include: true,
                        query_pos: qpos,
                        contiguous: true,
                        info,
                    }]
                })
                .collect(),
        })
    }

    /// `fts:matchTokenInfos`: where the tokens occur in the text as a
    /// phrase. A query token that is a stop word matches any token.
    fn match_token_infos(&self, tokens: &[String], o: &Options) -> R<Vec<TokenInfo>> {
        enum Q {
            Any,
            Key(String),
            Wild(Wildcard),
        }
        let mut qs = Vec::with_capacity(tokens.len());
        for t in tokens {
            let stop = o
                .stop_words
                .as_ref()
                .is_some_and(|s| s.contains(&urdr_collation::fold(t)));
            qs.push(if stop {
                Q::Any
            } else if o.wildcards && t.contains(['.', '\\']) {
                let surface = surface_key(
                    &key::query_surface(t, o.case),
                    if o.case == Case::Insensitive {
                        Case::Insensitive
                    } else {
                        Case::Sensitive
                    },
                    o.diacritics_sensitive,
                );
                match Wildcard::parse(&surface) {
                    Some(w) => Q::Wild(w),
                    None => {
                        return Err(XqftError::Code(
                            "FTDY0020",
                            format!("'{t}' is not a valid wildcard expression"),
                        ));
                    }
                }
            } else {
                Q::Key(query_key(t, o))
            });
        }
        let n = self.text.tokens.len();
        let k = qs.len();
        if k == 0 || k > n {
            return Ok(Vec::new());
        }
        let keys = self.text_keys(o);
        let surfaces = if qs.iter().any(|q| matches!(q, Q::Wild(_))) {
            Some(self.surface_keys(o))
        } else {
            None
        };
        let mut out = Vec::new();
        for start in 0..=n - k {
            let ok = qs.iter().enumerate().all(|(i, q)| match q {
                Q::Any => true,
                Q::Key(key) => keys[start + i] == *key,
                Q::Wild(w) => surfaces.as_ref().is_some_and(|s| w.matches(&s[start + i])),
            });
            if ok {
                let first = &self.text.tokens[start];
                let last = &self.text.tokens[start + k - 1];
                out.push(TokenInfo {
                    start_pos: first.pos,
                    end_pos: last.pos,
                    start_sent: first.sent,
                    end_sent: last.sent,
                    start_para: first.para,
                    end_para: last.para,
                });
            }
        }
        check(out.len())?;
        Ok(out)
    }

    /// `fts:ApplyFTContent`.
    fn content(&self, m: AllMatches, c: Content) -> AllMatches {
        let last = self.text.tokens.last().map_or(-1, |t| t.pos);
        let first = self.text.tokens.first().map_or(0, |t| t.pos);
        match c {
            Content::AtStart | Content::AtEnd => AllMatches {
                stoken_num: m.stoken_num,
                matches: m
                    .matches
                    .into_iter()
                    .filter(|mm| {
                        mm.iter().any(|s| {
                            s.include
                                && if c == Content::AtStart {
                                    s.info.start_pos == first
                                } else {
                                    s.info.end_pos == last
                                }
                        })
                    })
                    .collect(),
            },
            Content::EntireContent => {
                // Every token of the text is covered by the includes,
                // each of them contiguous (one joined by `window` from
                // words apart is not).
                let all: HashSet<i64> = self.text.tokens.iter().map(|t| t.pos).collect();
                AllMatches {
                    stoken_num: m.stoken_num,
                    matches: m
                        .matches
                        .into_iter()
                        .filter(|mm| {
                            !all.is_empty()
                                && mm.iter().filter(|s| s.include).all(|s| s.contiguous)
                                && covered(mm) == all
                        })
                        .collect(),
                }
            }
        }
    }
}

fn max_query_pos(m: &AllMatches) -> Option<i64> {
    m.matches.iter().flatten().map(|s| s.query_pos).max()
}

/// `fts:ApplyFTOr`.
fn ft_or(mut a: AllMatches, b: AllMatches) -> AllMatches {
    a.stoken_num = a.stoken_num.max(b.stoken_num);
    a.matches.extend(b.matches);
    a
}

/// `fts:ApplyFTAnd`: every pair of matches.
fn ft_and(a: AllMatches, b: AllMatches) -> R<AllMatches> {
    check(a.matches.len().saturating_mul(b.matches.len()))?;
    let mut out = Vec::with_capacity(a.matches.len() * b.matches.len());
    for m1 in &a.matches {
        for m2 in &b.matches {
            let mut m = m1.clone();
            m.extend_from_slice(m2);
            out.push(m);
        }
    }
    Ok(AllMatches {
        stoken_num: a.stoken_num.max(b.stoken_num),
        matches: out,
    })
}

/// `fts:ApplyFTUnaryNot`: one inverted string match from each match, in
/// every combination.
fn ft_unary_not(a: AllMatches) -> R<AllMatches> {
    let mut acc: Vec<Match> = vec![Vec::new()];
    for m in a.matches.iter().rev() {
        check(acc.len().saturating_mul(m.len()))?;
        let mut next = Vec::with_capacity(acc.len() * m.len());
        for s in m {
            let inverted = StringMatch {
                include: !s.include,
                ..*s
            };
            for rest in &acc {
                let mut n = Vec::with_capacity(rest.len() + 1);
                n.push(inverted);
                n.extend_from_slice(rest);
                next.push(n);
            }
        }
        acc = next;
    }
    Ok(AllMatches {
        stoken_num: a.stoken_num,
        matches: acc,
    })
}

fn covered(m: &Match) -> HashSet<i64> {
    m.iter()
        .filter(|s| s.include)
        .flat_map(|s| s.info.start_pos..=s.info.end_pos)
        .collect()
}

/// `fts:ApplyFTMildNot`.
fn ft_mild_not(a: AllMatches, b: AllMatches) -> R<AllMatches> {
    let has_exclude = |x: &AllMatches| x.matches.iter().flatten().any(|s| !s.include);
    if has_exclude(&a) || has_exclude(&b) {
        return Err(XqftError::Code(
            "FTDY0017",
            "an operand of 'not in' contains 'ftnot'".into(),
        ));
    }
    if !b.matches.iter().flatten().any(|s| s.include) {
        return Ok(a);
    }
    let sets2: Vec<HashSet<i64>> = b.matches.iter().map(covered).collect();
    let matches = a
        .matches
        .into_iter()
        .filter(|m1| {
            let p1 = covered(m1);
            sets2.iter().all(|p2| p1.iter().any(|p| !p2.contains(p)))
        })
        .collect();
    Ok(AllMatches {
        stoken_num: a.stoken_num,
        matches,
    })
}

/// `fts:ApplyFTOrder`.
fn ft_order(a: AllMatches) -> AllMatches {
    let consistent = |x: &StringMatch, y: &StringMatch| {
        (x.info.start_pos <= y.info.start_pos && x.query_pos <= y.query_pos)
            || (x.info.start_pos >= y.info.start_pos && x.query_pos >= y.query_pos)
    };
    let matches = a
        .matches
        .into_iter()
        .filter(|m| {
            let incl: Vec<&StringMatch> = m.iter().filter(|s| s.include).collect();
            incl.iter().all(|x| incl.iter().all(|y| consistent(x, y)))
        })
        .map(|m| {
            let incl: Vec<StringMatch> = m.iter().filter(|s| s.include).copied().collect();
            let mut out = incl.clone();
            out.extend(
                m.iter()
                    .filter(|s| !s.include && incl.iter().all(|i| consistent(s, i)))
                    .copied(),
            );
            out
        })
        .collect();
    AllMatches {
        stoken_num: a.stoken_num,
        matches,
    }
}

/// The start and end of a token info in `unit`.
fn span(i: &TokenInfo, paragraph: bool) -> (i64, i64) {
    if paragraph {
        (i.start_para, i.end_para)
    } else {
        (i.start_sent, i.end_sent)
    }
}

/// Whether two spans of sentences (or paragraphs) are inside one and
/// the same sentence.
fn same_unit(a: (i64, i64), b: (i64, i64)) -> bool {
    a.0 == a.1 && b.0 == b.1 && a.0 == b.0
}

/// `fts:ApplyFTScope`.
fn ft_scope(a: AllMatches, same: bool, paragraph: bool) -> AllMatches {
    let matches = a
        .matches
        .into_iter()
        .filter_map(|m| {
            let incl: Vec<StringMatch> = m.iter().filter(|s| s.include).copied().collect();
            let spans: Vec<(i64, i64)> = incl.iter().map(|s| span(&s.info, paragraph)).collect();
            let keep = if same {
                spans
                    .iter()
                    .all(|&(s, e)| s == e && s > 0 && spans.iter().all(|&(s2, _)| s2 == s))
            } else {
                // Full Text 3.0: at least two includes, no two of them
                // inside one and the same sentence. An include that spans
                // several sentences is in none of them alone.
                spans.len() >= 2
                    && spans.iter().enumerate().all(|(i, &a)| {
                        spans
                            .iter()
                            .enumerate()
                            .all(|(j, &b)| i == j || !same_unit(a, b))
                    })
            };
            if !keep {
                return None;
            }
            let mut out = incl.clone();
            out.extend(m.iter().filter(|s| !s.include).copied().filter(|x| {
                let (xs, xe) = span(&x.info, paragraph);
                if same {
                    xs == 0 || (xs == xe && spans.iter().all(|&(s, _)| s == xs))
                } else {
                    spans.iter().all(|&a| !same_unit(a, (xs, xe)))
                }
            }));
            Some(out)
        })
        .collect();
    AllMatches {
        stoken_num: a.stoken_num,
        matches,
    }
}

/// `fts:joinIncludes`: the includes of a match as one, from the first
/// token of any to the last (`window` and `distance` give their matches
/// as one span).
fn join_includes(incl: &[StringMatch]) -> Option<StringMatch> {
    let first = incl.first()?;
    let min = incl.iter().map(|s| s.info.start_pos).min()?;
    let max = incl.iter().map(|s| s.info.end_pos).max()?;
    let covered: HashSet<i64> = incl
        .iter()
        .flat_map(|s| s.info.start_pos..=s.info.end_pos)
        .collect();
    let contiguous = (min..=max).all(|p| covered.contains(&p)) && incl.iter().all(|s| s.contiguous);
    // As the formal semantics, the end sentence and paragraph are those
    // of the last include's start.
    Some(StringMatch {
        include: true,
        query_pos: first.query_pos,
        contiguous,
        info: TokenInfo {
            start_pos: min,
            end_pos: max,
            start_sent: incl.iter().map(|s| s.info.start_sent).min()?,
            end_sent: incl.iter().map(|s| s.info.start_sent).max()?,
            start_para: incl.iter().map(|s| s.info.start_para).min()?,
            end_para: incl.iter().map(|s| s.info.start_para).max()?,
        },
    })
}

/// Start and end of a token info in a unit.
fn unit_span(i: &TokenInfo, unit: Unit) -> (i64, i64) {
    match unit {
        Unit::Words => (i.start_pos, i.end_pos),
        Unit::Sentences => (i.start_sent, i.end_sent),
        Unit::Paragraphs => (i.start_para, i.end_para),
    }
}

/// `fts:ApplyFTWindow`.
fn ft_window(a: AllMatches, n: i64, unit: Unit) -> R<AllMatches> {
    let mut out = Vec::new();
    for m in a.matches {
        let incl: Vec<StringMatch> = m.iter().filter(|s| s.include).copied().collect();
        let (Some(min), Some(max)) = (
            incl.iter().map(|s| unit_span(&s.info, unit).0).min(),
            incl.iter().map(|s| unit_span(&s.info, unit).1).max(),
        ) else {
            continue;
        };
        let mut start = max.saturating_sub(n).saturating_add(1);
        while start <= min {
            let end = start.saturating_add(n).saturating_sub(1);
            let mut nm: Match = join_includes(&incl).into_iter().collect();
            nm.extend(m.iter().filter(|s| !s.include).copied().filter(|x| {
                let (xs, xe) = unit_span(&x.info, unit);
                xs >= start && xe <= end
            }));
            out.push(nm);
            check(out.len())?;
            start += 1;
        }
    }
    Ok(AllMatches {
        stoken_num: a.stoken_num,
        matches: out,
    })
}

/// The distance between two token infos in `unit` (`fts:wordDistance`
/// and its relatives): sorted by word position, the units between them.
fn distance(a: &TokenInfo, b: &TokenInfo, unit: Unit) -> i64 {
    let (x, y) = if (a.start_pos, a.end_pos) <= (b.start_pos, b.end_pos) {
        (a, b)
    } else {
        (b, a)
    };
    unit_span(y, unit).0 - unit_span(x, unit).1 - 1
}

/// `fts:ApplyFTDistance`.
fn ft_distance(a: AllMatches, r: Range, unit: Unit) -> AllMatches {
    let matches = a
        .matches
        .into_iter()
        .filter_map(|m| {
            let mut incl: Vec<StringMatch> = m.iter().filter(|s| s.include).copied().collect();
            incl.sort_by_key(|s| unit_span(&s.info, unit));
            let keep = incl
                .windows(2)
                .all(|w| r.contains(distance(&w[0].info, &w[1].info, unit)));
            if !keep {
                return None;
            }
            let mut out: Match = join_includes(&incl).into_iter().collect();
            out.extend(m.iter().filter(|s| !s.include).copied().filter(|x| {
                incl.iter()
                    .any(|i| r.contains(distance(&i.info, &x.info, unit)))
            }));
            Some(out)
        })
        .collect();
    AllMatches {
        stoken_num: a.stoken_num,
        matches,
    }
}

/// Every set of exactly `k` of the matches, by index.
fn combinations(n: usize, k: usize, out: &mut Vec<Vec<usize>>) -> R<()> {
    fn go(
        n: usize,
        k: usize,
        cur: &mut Vec<usize>,
        start: usize,
        out: &mut Vec<Vec<usize>>,
    ) -> R<()> {
        if cur.len() == k {
            out.push(cur.clone());
            return check(out.len());
        }
        for i in start..n {
            if n - i < k - cur.len() {
                break;
            }
            cur.push(i);
            go(n, k, cur, i + 1, out)?;
            cur.pop();
        }
        Ok(())
    }
    go(n, k, &mut Vec::new(), 0, out)
}

/// `fts:ApplyFTTimes`: the matches taken a number of times in `r`.
///
/// The formal semantics forms every combination of at least `m`
/// matches and joins it with the negation of every combination of more
/// than `n` (`fts:FormRange`), which grows exponentially with the number
/// of matches. This computes the same answer in a smaller form:
///
/// - `at least n`: each combination of exactly `n` matches, and the
///   combination of all of them. A larger combination can only pass a
///   positional filter that `n` of its consecutive matches also pass,
///   except `entire content`, which the combination of all covers.
/// - Otherwise: each combination of `m` to `n` matches, with every other
///   match as excludes (it must not occur too, within whatever scope a
///   later filter keeps). A combination with `k` matches then stands
///   for "exactly these `k`", as the negated larger combinations do.
fn times_filter(a: AllMatches, r: Range) -> R<AllMatches> {
    if a.matches.iter().flatten().any(|s| !s.include) {
        return Err(XqftError::Code(
            "XPST0003",
            "'occurs … times' cannot apply to a selection with 'ftnot'".into(),
        ));
    }
    let count = a.matches.len();
    let to_usize = |n: i64| usize::try_from(n.max(0)).unwrap_or(usize::MAX);
    let merge = |idx: &[usize]| -> Match {
        idx.iter()
            .flat_map(|&i| a.matches[i].iter().copied())
            .collect()
    };
    let mut out = Vec::new();
    let (lo, hi) = match r {
        Range::AtLeast(n) => {
            let n = to_usize(n);
            if n <= count {
                let mut sets = Vec::new();
                combinations(count, n, &mut sets)?;
                if n < count {
                    sets.push((0..count).collect());
                }
                out = sets.iter().map(|s| merge(s)).collect();
            }
            return Ok(AllMatches {
                stoken_num: a.stoken_num,
                matches: out,
            });
        }
        Range::Exactly(n) => (n, n),
        Range::AtMost(n) => (0, n),
        Range::FromTo(m, n) => (m, n),
    };
    if hi < 0 || lo > hi || to_usize(lo) > count {
        // `at most -1` or `from 3 to 1`: never.
        return Ok(AllMatches {
            stoken_num: a.stoken_num,
            matches: out,
        });
    }
    for k in to_usize(lo)..=to_usize(hi).min(count) {
        let mut sets = Vec::new();
        combinations(count, k, &mut sets)?;
        for set in sets {
            let mut m = merge(&set);
            let chosen: HashSet<StringMatch> = m.iter().copied().collect();
            let mut excludes: Vec<StringMatch> = Vec::new();
            for (i, other) in a.matches.iter().enumerate() {
                if set.contains(&i) {
                    continue;
                }
                // The other match must not occur: one of its string
                // matches that the combination does not include must be
                // absent. With none such, it is in the text whenever the
                // combination is, and the combination fails.
                let mut rest = other.iter().filter(|s| !chosen.contains(s)).peekable();
                if rest.peek().is_none() {
                    excludes.extend(other.first().map(|s| StringMatch {
                        include: false,
                        ..*s
                    }));
                } else {
                    excludes.extend(rest.map(|s| StringMatch {
                        include: false,
                        ..*s
                    }));
                }
            }
            excludes.sort_by_key(|s| (s.info.start_pos, s.info.end_pos, s.query_pos));
            excludes.dedup();
            m.extend(excludes);
            out.push(m);
            check(out.len())?;
        }
    }
    Ok(AllMatches {
        stoken_num: a.stoken_num,
        matches: out,
    })
}

#[cfg(test)]
mod tests;
