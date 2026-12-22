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
mod copies_made_once;
mod core;
mod datetime;
mod declared_calls;
mod default_collation_pragma;
mod divided_loops;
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
mod late_items;
mod lent_threads;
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
mod tree_places;
mod truth_values;
mod typed;
mod typed_update;
mod typeswitch_names;
mod unescaped_text;
mod unions_of_steps;
mod unparsed_entities;
mod update;
mod validation;
mod values_of_few_items;
mod values_passed_on;
mod versions;
mod xpath1_compatibility;
mod xpath_evaluate;
mod xquery_full_text;

/// Some tests count the trees a query builds, and
/// `urdr_xdm::TreeId::allocated` counts the trees of every thread. The
/// tests that build trees on every core for minutes wait while another
/// test counts.
mod counting_trees {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTING: AtomicUsize = AtomicUsize::new(0);

    /// Held by a test while it counts trees.
    pub(crate) struct Counting(());

    /// Says that a test counts trees from now until the returned value is
    /// dropped.
    pub(crate) fn begin() -> Counting {
        COUNTING.fetch_add(1, Ordering::SeqCst);
        Counting(())
    }

    impl Drop for Counting {
        fn drop(&mut self) {
            COUNTING.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Returns when no test counts trees.
    pub(crate) fn wait() {
        while COUNTING.load(Ordering::SeqCst) > 0 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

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
