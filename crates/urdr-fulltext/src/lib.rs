//! Full-text search (track `docs/work-packages/full-text.md`).
//!
//! Full-text search finds words inside running text: a word in a
//! dictionary example, a phrase in an edition. Text is first cut into
//! words and each word is brought to one search form by an
//! [`analysis::Analyzer`]; the inverted index (FT-02, decision 66) then
//! files each unit under the search forms of its words.
//!
//! The analyzers, definitions, unit reading, matching, ranking and
//! snippets live in `urdr-fulltext-core`, which needs no storage, and are
//! re-exported here. This crate adds the inverted index.
//!
//! Layer: 4. See `ARCHITECTURE.md` for what this crate may depend on.
#![forbid(unsafe_code)]

mod build;
mod check;
mod edit;
mod index;
mod number;
mod shared;

pub use urdr_fulltext_core::analysis;
pub use urdr_fulltext_core::pattern;
pub use urdr_fulltext_core::{
    ANALYZER_VERSION, AnalysisConfig, AnalysisError, Analyzer, DEFAULT_CHOICE, DEFAULT_INLINE,
    DEFAULT_PREFER, FtQuery, FullTextDef, HighlightTerms, Language, Lemmatizer, Location, Locator,
    MAX_DEF_BYTES, MAX_PREFIX_TERMS, MAX_TERM, Mark, MarkKind, Rule, Snippet, TEI_NS, Token,
    UnitText, medieval_latin_rules, read_unit, snippet,
};

pub use build::{DocWords, FullTextBuild, FullTextReader, ReadBuffers};
pub use check::{FullTextTree, StoredWords};
pub use index::{BUILD_MEMORY, FtHit, FullTextHandle, FullTextIndex, FullTextParts};
