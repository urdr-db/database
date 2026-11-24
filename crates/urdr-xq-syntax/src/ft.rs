//! The syntax tree of XQuery and XPath Full Text 3.0 (FT-06).
//!
//! A full-text query is written after `contains text`:
//!
//! ```text
//! $book/title contains text "dog" ftand "cat" window 5 words using stemming
//! ```
//!
//! The part after `contains text` is a *full-text selection*
//! ([`FtSelection`]): words and phrases combined with `ftand`, `ftor`,
//! `ftnot` and `not in`, narrowed by *positional filters* (`ordered`,
//! `window`, `distance`, `same sentence`, `at start`, …) and tuned by
//! *match options* (`using stemming`, `using case sensitive`, …). The
//! names follow the grammar of the specification
//! (<https://www.w3.org/TR/xpath-full-text-30/>).

use crate::ast::{Expr, Name, Pragma};
use crate::span::Span;

/// A full-text selection with its span.
#[derive(Debug, Clone, PartialEq)]
pub struct FtSelection<E = Expr> {
    /// What kind of selection it is.
    pub kind: FtSelectionKind<E>,
    /// Where it is written.
    pub span: Span,
}

impl<E> FtSelection<E> {
    /// Creates a selection.
    pub fn new(kind: FtSelectionKind<E>, span: Span) -> Self {
        Self { kind, span }
    }
}

/// The kinds of full-text selection.
#[derive(Debug, Clone, PartialEq)]
pub enum FtSelectionKind<E = Expr> {
    /// Words or a phrase (`FTWords`), optionally with `occurs … times`.
    Words {
        /// The words: a literal or an enclosed expression.
        value: FtWordsValue<E>,
        /// How several words combine (`any`, `all words`, `phrase`, …).
        anyall: FtAnyAll,
        /// `occurs … times`.
        times: Option<FtRange<E>>,
    },
    /// `a ftor b ftor …` (two or more operands).
    Or(Vec<FtSelection<E>>),
    /// `a ftand b ftand …` (two or more operands).
    And(Vec<FtSelection<E>>),
    /// `a not in b`: matches of `a` that do not overlap matches of `b`.
    MildNot(Box<FtSelection<E>>, Box<FtSelection<E>>),
    /// `ftnot a`.
    Not(Box<FtSelection<E>>),
    /// A selection with match options and a weight
    /// (`FTPrimaryWithOptions`).
    WithOptions {
        /// The selection the options apply to.
        selection: Box<FtSelection<E>>,
        /// `using …` options, in the order written.
        options: Vec<FtMatchOption>,
        /// `weight { … }`.
        weight: Option<Box<E>>,
    },
    /// A selection followed by positional filters, applied in order.
    Filtered {
        /// The selection filtered.
        selection: Box<FtSelection<E>>,
        /// The filters, in the order written.
        filters: Vec<FtPosFilter<E>>,
    },
    /// `(# pragma #) { selection }`.
    Extension {
        /// The pragmas.
        pragmas: Vec<Pragma>,
        /// The selection, if the braces are not empty.
        selection: Option<Box<FtSelection<E>>>,
    },
}

/// The words of an `FTWords`.
#[derive(Debug, Clone, PartialEq)]
pub enum FtWordsValue<E = Expr> {
    /// A string literal, with escapes resolved.
    Literal(String),
    /// `{ expr }`: the strings the expression returns.
    Expr(Box<E>),
}

/// How the words of an `FTWords` combine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FtAnyAll {
    /// `any`: any one of the strings, each a phrase. The default.
    #[default]
    Any,
    /// `any word`: any one of the words.
    AnyWord,
    /// `all`: all of the strings, each a phrase.
    All,
    /// `all words`: all of the words.
    AllWords,
    /// `phrase`: all the words as one phrase.
    Phrase,
}

/// A range of counts: `exactly n`, `at least n`, `at most n`, `from m to n`.
#[derive(Debug, Clone, PartialEq)]
pub enum FtRange<E = Expr> {
    /// `exactly n`.
    Exactly(Box<E>),
    /// `at least n`.
    AtLeast(Box<E>),
    /// `at most n`.
    AtMost(Box<E>),
    /// `from m to n`.
    FromTo(Box<E>, Box<E>),
}

/// The unit of `window` and `distance`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtUnit {
    /// `words`.
    Words,
    /// `sentences`.
    Sentences,
    /// `paragraphs`.
    Paragraphs,
}

/// The unit of `same` and `different`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtBigUnit {
    /// `sentence`.
    Sentence,
    /// `paragraph`.
    Paragraph,
}

/// Where in the text a match must be (`FTContent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtContent {
    /// `at start`.
    AtStart,
    /// `at end`.
    AtEnd,
    /// `entire content`.
    EntireContent,
}

/// A positional filter.
#[derive(Debug, Clone, PartialEq)]
pub enum FtPosFilter<E = Expr> {
    /// `ordered`.
    Ordered,
    /// `window n unit`.
    Window(Box<E>, FtUnit),
    /// `distance range unit`.
    Distance(FtRange<E>, FtUnit),
    /// `same unit` (`true`) or `different unit` (`false`).
    Scope(bool, FtBigUnit),
    /// `at start`, `at end`, `entire content`.
    Content(FtContent),
}

/// A match option.
#[derive(Debug, Clone, PartialEq)]
pub enum FtMatchOption {
    /// `language "cs"`.
    Language(String),
    /// `wildcards` (`true`) or `no wildcards`.
    Wildcards(bool),
    /// `thesaurus …` or `no thesaurus`.
    Thesaurus(FtThesaurusOption),
    /// `stemming` (`true`) or `no stemming`.
    Stemming(bool),
    /// `case …`, `lowercase`, `uppercase`.
    Case(FtCase),
    /// `diacritics sensitive` (`true`) or `diacritics insensitive`.
    Diacritics(bool),
    /// `stop words …` or `no stop words`.
    StopWords(FtStopWordOption),
    /// `option name "value"`.
    Extension {
        /// The option name.
        name: Name,
        /// The value.
        value: String,
    },
}

impl FtMatchOption {
    /// The option's group: a selection may name each group once
    /// (`FTST0019`). Extension options form no group.
    #[must_use]
    pub fn group(&self) -> Option<&'static str> {
        Some(match self {
            Self::Language(_) => "language",
            Self::Wildcards(_) => "wildcards",
            Self::Thesaurus(_) => "thesaurus",
            Self::Stemming(_) => "stemming",
            Self::Case(_) => "case",
            Self::Diacritics(_) => "diacritics",
            Self::StopWords(_) => "stop words",
            Self::Extension { .. } => return None,
        })
    }
}

/// The case option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtCase {
    /// `case insensitive`.
    Insensitive,
    /// `case sensitive`.
    Sensitive,
    /// `lowercase`: the text must be in lower case.
    Lowercase,
    /// `uppercase`: the text must be in upper case.
    Uppercase,
}

/// The thesaurus option.
#[derive(Debug, Clone, PartialEq)]
pub enum FtThesaurusOption {
    /// `no thesaurus`.
    None,
    /// `thesaurus …`: the default thesaurus and/or named ones.
    Thesauri {
        /// `default` is among them.
        default: bool,
        /// The named thesauri.
        ids: Vec<FtThesaurusId>,
    },
}

/// `at "uri" relationship "rel" n levels`.
#[derive(Debug, Clone, PartialEq)]
pub struct FtThesaurusId {
    /// The thesaurus URI.
    pub uri: String,
    /// The relationship to follow.
    pub relationship: Option<String>,
    /// How many levels to follow.
    pub levels: Option<FtLiteralRange>,
    /// Where it is written.
    pub span: Span,
}

/// A range of literal counts, as in `exactly 2 levels`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtLiteralRange {
    /// `exactly n`.
    Exactly(u64),
    /// `at least n`.
    AtLeast(u64),
    /// `at most n`.
    AtMost(u64),
    /// `from m to n`.
    FromTo(u64, u64),
}

/// The stop-word option.
#[derive(Debug, Clone, PartialEq)]
pub enum FtStopWordOption {
    /// `no stop words`.
    None,
    /// `stop words …`.
    StopWords {
        /// The list to start from; `None` for `default`.
        base: Option<FtStopWords>,
        /// `union …` (`true`) and `except …` (`false`), in order.
        changes: Vec<(bool, FtStopWords)>,
    },
}

/// A stop-word list.
#[derive(Debug, Clone, PartialEq)]
pub enum FtStopWords {
    /// `at "uri"`.
    At(String, Span),
    /// `("a", "the", …)`.
    List(Vec<String>),
}

impl<E> FtSelection<E> {
    /// The expressions inside the selection (enclosed words, counts,
    /// weights), in the order written.
    pub fn exprs(&self) -> Vec<&E> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect<'a>(&'a self, out: &mut Vec<&'a E>) {
        match &self.kind {
            FtSelectionKind::Words { value, times, .. } => {
                if let FtWordsValue::Expr(e) = value {
                    out.push(e);
                }
                if let Some(r) = times {
                    r.collect(out);
                }
            }
            FtSelectionKind::Or(ops) | FtSelectionKind::And(ops) => {
                for o in ops {
                    o.collect(out);
                }
            }
            FtSelectionKind::MildNot(a, b) => {
                a.collect(out);
                b.collect(out);
            }
            FtSelectionKind::Not(a) => a.collect(out),
            FtSelectionKind::WithOptions {
                selection, weight, ..
            } => {
                selection.collect(out);
                if let Some(w) = weight {
                    out.push(w);
                }
            }
            FtSelectionKind::Filtered { selection, filters } => {
                selection.collect(out);
                for f in filters {
                    match f {
                        FtPosFilter::Window(e, _) => out.push(e),
                        FtPosFilter::Distance(r, _) => r.collect(out),
                        _ => {}
                    }
                }
            }
            FtSelectionKind::Extension { selection, .. } => {
                if let Some(s) = selection {
                    s.collect(out);
                }
            }
        }
    }

    /// Calls `f` on every match option in the selection.
    pub fn for_each_option_mut(&mut self, f: &mut impl FnMut(&mut FtMatchOption)) {
        match &mut self.kind {
            FtSelectionKind::Words { .. } => {}
            FtSelectionKind::Or(ops) | FtSelectionKind::And(ops) => {
                for o in ops {
                    o.for_each_option_mut(f);
                }
            }
            FtSelectionKind::MildNot(a, b) => {
                a.for_each_option_mut(f);
                b.for_each_option_mut(f);
            }
            FtSelectionKind::Not(a) => a.for_each_option_mut(f),
            FtSelectionKind::WithOptions {
                selection, options, ..
            } => {
                for o in options {
                    f(o);
                }
                selection.for_each_option_mut(f);
            }
            FtSelectionKind::Filtered { selection, .. } => selection.for_each_option_mut(f),
            FtSelectionKind::Extension { selection, .. } => {
                if let Some(s) = selection {
                    s.for_each_option_mut(f);
                }
            }
        }
    }

    /// The expressions inside the selection, mutably, in the order
    /// written.
    pub fn exprs_mut(&mut self) -> Vec<&mut E> {
        let mut out = Vec::new();
        self.collect_mut(&mut out);
        out
    }

    fn collect_mut<'a>(&'a mut self, out: &mut Vec<&'a mut E>) {
        match &mut self.kind {
            FtSelectionKind::Words { value, times, .. } => {
                if let FtWordsValue::Expr(e) = value {
                    out.push(e);
                }
                if let Some(r) = times {
                    r.collect_mut(out);
                }
            }
            FtSelectionKind::Or(ops) | FtSelectionKind::And(ops) => {
                for o in ops {
                    o.collect_mut(out);
                }
            }
            FtSelectionKind::MildNot(a, b) => {
                a.collect_mut(out);
                b.collect_mut(out);
            }
            FtSelectionKind::Not(a) => a.collect_mut(out),
            FtSelectionKind::WithOptions {
                selection, weight, ..
            } => {
                selection.collect_mut(out);
                if let Some(w) = weight {
                    out.push(w);
                }
            }
            FtSelectionKind::Filtered { selection, filters } => {
                selection.collect_mut(out);
                for f in filters {
                    match f {
                        FtPosFilter::Window(e, _) => out.push(e),
                        FtPosFilter::Distance(r, _) => r.collect_mut(out),
                        _ => {}
                    }
                }
            }
            FtSelectionKind::Extension { selection, .. } => {
                if let Some(s) = selection {
                    s.collect_mut(out);
                }
            }
        }
    }

    /// The same selection with each expression replaced by `f` of it, in
    /// the order written; the first error stops.
    ///
    /// # Errors
    /// The first error `f` returns.
    pub fn try_map<E2, X>(
        self,
        f: &mut impl FnMut(E) -> Result<E2, X>,
    ) -> Result<FtSelection<E2>, X> {
        let kind = match self.kind {
            FtSelectionKind::Words {
                value,
                anyall,
                times,
            } => FtSelectionKind::Words {
                value: match value {
                    FtWordsValue::Literal(l) => FtWordsValue::Literal(l),
                    FtWordsValue::Expr(e) => FtWordsValue::Expr(Box::new(f(*e)?)),
                },
                anyall,
                times: times.map(|r| r.try_map(f)).transpose()?,
            },
            FtSelectionKind::Or(ops) => FtSelectionKind::Or(
                ops.into_iter()
                    .map(|o| o.try_map(f))
                    .collect::<Result<_, _>>()?,
            ),
            FtSelectionKind::And(ops) => FtSelectionKind::And(
                ops.into_iter()
                    .map(|o| o.try_map(f))
                    .collect::<Result<_, _>>()?,
            ),
            FtSelectionKind::MildNot(a, b) => {
                FtSelectionKind::MildNot(Box::new(a.try_map(f)?), Box::new(b.try_map(f)?))
            }
            FtSelectionKind::Not(a) => FtSelectionKind::Not(Box::new(a.try_map(f)?)),
            FtSelectionKind::WithOptions {
                selection,
                options,
                weight,
            } => FtSelectionKind::WithOptions {
                selection: Box::new(selection.try_map(f)?),
                options,
                weight: weight.map(|w| f(*w).map(Box::new)).transpose()?,
            },
            FtSelectionKind::Filtered { selection, filters } => FtSelectionKind::Filtered {
                selection: Box::new(selection.try_map(f)?),
                filters: filters
                    .into_iter()
                    .map(|p| {
                        Ok(match p {
                            FtPosFilter::Ordered => FtPosFilter::Ordered,
                            FtPosFilter::Window(e, u) => FtPosFilter::Window(Box::new(f(*e)?), u),
                            FtPosFilter::Distance(r, u) => FtPosFilter::Distance(r.try_map(f)?, u),
                            FtPosFilter::Scope(s, u) => FtPosFilter::Scope(s, u),
                            FtPosFilter::Content(c) => FtPosFilter::Content(c),
                        })
                    })
                    .collect::<Result<_, X>>()?,
            },
            FtSelectionKind::Extension { pragmas, selection } => FtSelectionKind::Extension {
                pragmas,
                selection: selection.map(|s| s.try_map(f).map(Box::new)).transpose()?,
            },
        };
        Ok(FtSelection {
            kind,
            span: self.span,
        })
    }

    /// The same selection with each expression replaced by `f` of it.
    pub fn map<E2>(self, f: &mut impl FnMut(E) -> E2) -> FtSelection<E2> {
        match self.try_map(&mut |e| Ok::<_, std::convert::Infallible>(f(e))) {
            Ok(s) => s,
            Err(never) => match never {},
        }
    }
}

impl<E: Clone> FtSelection<E> {
    /// A copy of the selection with each expression replaced by `f` of
    /// it, in the order written; the first error stops.
    ///
    /// # Errors
    /// The first error `f` returns.
    pub fn try_map_ref<E2, X>(
        &self,
        f: &mut impl FnMut(&E) -> Result<E2, X>,
    ) -> Result<FtSelection<E2>, X> {
        self.clone().try_map(&mut |e: E| f(&e))
    }
}

impl<E> FtRange<E> {
    fn collect<'a>(&'a self, out: &mut Vec<&'a E>) {
        match self {
            FtRange::Exactly(e) | FtRange::AtLeast(e) | FtRange::AtMost(e) => out.push(e),
            FtRange::FromTo(a, b) => {
                out.push(a);
                out.push(b);
            }
        }
    }

    fn collect_mut<'a>(&'a mut self, out: &mut Vec<&'a mut E>) {
        match self {
            FtRange::Exactly(e) | FtRange::AtLeast(e) | FtRange::AtMost(e) => out.push(e),
            FtRange::FromTo(a, b) => {
                out.push(a);
                out.push(b);
            }
        }
    }

    fn try_map<E2, X>(self, f: &mut impl FnMut(E) -> Result<E2, X>) -> Result<FtRange<E2>, X> {
        Ok(match self {
            FtRange::Exactly(e) => FtRange::Exactly(Box::new(f(*e)?)),
            FtRange::AtLeast(e) => FtRange::AtLeast(Box::new(f(*e)?)),
            FtRange::AtMost(e) => FtRange::AtMost(Box::new(f(*e)?)),
            FtRange::FromTo(a, b) => FtRange::FromTo(Box::new(f(*a)?), Box::new(f(*b)?)),
        })
    }
}
