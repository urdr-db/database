//! Full-text search (track `docs/work-packages/full-text.md`).
//!
//! Full-text search finds words inside running text: a word in a
//! dictionary example, a phrase in an edition. Text is first cut into
//! words and each word is brought to one search form by an
//! [`analysis::Analyzer`]; the inverted index (FT-02, decision 66) then
//! files each unit under the search forms of its words.
//!
//! Layer: 4. See `ARCHITECTURE.md` for what this crate may depend on.
#![forbid(unsafe_code)]

pub mod analysis;

pub use analysis::{
    ANALYZER_VERSION, AnalysisConfig, AnalysisError, Analyzer, Language, Lemmatizer, Rule, Token,
    medieval_latin_rules,
};
