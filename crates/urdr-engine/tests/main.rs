//! All of `urdr-engine`'s integration tests, built as one test program.
//!
//! Each file in `tests/` would otherwise be linked as its own program, with
//! its own copy of the whole query and storage stack, which filled the CI
//! runner's disk. Add a new test file here as a module; `autotests = false`
//! in Cargo.toml keeps Cargo from building it separately as well.

mod backup;
mod bulk;
mod collections;
mod compact;
mod conditional_store;
mod explain;
mod fn_transform;
mod format_upgrade;
mod fulltext;
mod import;
mod index_list;
mod lemma;
mod limits;
mod nesting_stack;
mod outline;
mod output;
mod path_index;
mod permissions;
mod range_index;
mod resources;
mod sandbox_files;
mod schema_import;
mod slice1;
mod stored_modules;
mod timezone;
mod transactions;
mod transform;
mod transform_stream;
mod update;
mod validation;
mod validation_languages;
mod variables;
