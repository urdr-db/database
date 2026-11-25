//! All of `urdr-xq-exec`'s integration tests, built as one test program.
//!
//! Each file in `tests/` would otherwise be linked as its own program, with
//! its own copy of the whole query and storage stack, which filled the CI
//! runner's disk. Add a new test file here as a module; `autotests = false`
//! in Cargo.toml keeps Cargo from building it separately as well.

mod analyze_string_zero_length;
mod collations;
mod constructors;
mod conversions_and_ranges;
mod core;
mod datetime;
mod default_collation_pragma;
mod division_and_number_words;
mod eval;
mod evaluate_once;
mod format_places;
mod fulltext;
mod functions;
mod index;
mod indexed_filter;
mod json;
mod json_validate;
mod modules;
mod namespace_axis;
mod resources;
mod schema_types;
mod schema_xpath;
mod static_scope;
mod typed;
mod unparsed_entities;
mod update;
mod validation;
mod versions;
mod xpath1_compatibility;
mod xpath_evaluate;
mod xquery_full_text;
