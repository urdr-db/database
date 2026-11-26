//! All of `urdr-xq-exec`'s integration tests, built as one test program.
//!
//! Each file in `tests/` would otherwise be linked as its own program, with
//! its own copy of the whole query and storage stack, which filled the CI
//! runner's disk. Add a new test file here as a module; `autotests = false`
//! in Cargo.toml keeps Cargo from building it separately as well.

#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

mod analyze_string_zero_length;
mod attributes_first;
mod built_in_place;
mod builtin_arguments;
mod calls_built_in_place;
mod collations;
mod constructors;
mod conversions_and_ranges;
mod copied_elements;
mod core;
mod datetime;
mod declared_calls;
mod default_collation_pragma;
mod division_and_number_words;
mod document_sets;
mod eval;
mod evaluate_once;
mod finished_result_documents;
mod format_places;
mod fulltext;
mod function_items_of_another_run;
mod functions;
mod grouping;
mod host_counts;
mod in_scope_namespaces;
mod index;
mod indexed_filter;
mod json;
mod json_validate;
mod kept_runs;
mod keyed_filter;
mod keyed_paths;
mod library_calls;
mod modules;
mod namespace_axis;
mod nested_call_limit;
mod prepared_steps;
mod resources;
mod result_document;
mod rising_maps;
mod scanned_descendants;
mod schema_types;
mod schema_xpath;
mod simple_content;
mod single_values;
mod static_scope;
mod truth_values;
mod typed;
mod typed_update;
mod typeswitch_names;
mod unescaped_text;
mod unparsed_entities;
mod update;
mod validation;
mod values_of_few_items;
mod values_passed_on;
mod versions;
mod xpath1_compatibility;
mod xpath_evaluate;
mod xquery_full_text;

/// A test file left out of the list above would never be built or run.
#[test]
fn every_test_file_is_a_module() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let main = std::fs::read_to_string(dir.join("main.rs")).unwrap();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.extension().is_some_and(|e| e == "rs") && name != "main" {
            assert!(
                main.contains(&format!("\nmod {name};\n")),
                "tests/{name}.rs is not declared in tests/main.rs, so it never runs"
            );
        }
    }
}
