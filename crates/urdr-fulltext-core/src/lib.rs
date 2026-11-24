//! Full-text search without storage (track `docs/work-packages/full-text.md`).
//!
//! Full-text search finds words inside running text: a word in a
//! dictionary example, a phrase in an edition. Text is first cut into
//! words and each word is brought to one search form by an
//! [`analysis::Analyzer`]. This crate holds everything that needs no
//! database: the analyzers, full-text definitions, reading a node's text
//! as a *unit*, matching queries, BM25 ranking and snippets. The query
//! engine uses it to search nodes directly (`ft:search`), so it builds
//! without the storage engine, for WebAssembly too. `urdr-fulltext` adds
//! the inverted index on top.
//!
//! Layer: 2. See `ARCHITECTURE.md` for what this crate may depend on.

#![forbid(unsafe_code)]

pub mod analysis;
mod def;
mod error;
pub mod milestone;
pub mod path;
pub mod pattern;
pub mod postings;
pub mod search;
pub mod unit;
pub mod xqft;

pub use analysis::{
    ANALYZER_VERSION, AnalysisConfig, AnalysisError, Analyzer, Language, Lemmatizer, Rule, Token,
    medieval_latin_rules,
};
pub use def::{DEFAULT_CHOICE, DEFAULT_INLINE, DEFAULT_PREFER, FullTextDef, MAX_DEF_BYTES, TEI_NS};
pub use error::{Result, TextError};
pub use milestone::{Location, Locator, Mark, MarkKind};
pub use pattern::TermPattern;
pub use search::{
    FtQuery, HighlightTerms, MAX_NEAR_PARTS, MAX_PREFIX_TERMS, MAX_TERM, Snippet, TextSearch,
    snippet,
};
pub use unit::{UnitText, read_unit};
