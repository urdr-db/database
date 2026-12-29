//! All of `urdr-engine`'s integration tests, built as one test program.
//!
//! Each file in `tests/` would otherwise be linked as its own program, with
//! its own copy of the whole query and storage stack, which filled the CI
//! runner's disk. Add a new test file here as a module; `autotests = false`
//! in Cargo.toml keeps Cargo from building it separately as well.

#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

mod backup;
mod bulk;
mod collection_pieces;
mod collections;
mod compact;
mod conditional_store;
mod counted;
mod disk_reserve;
mod doc_reads;
mod edit_reads;
mod explain;
mod fn_transform;
mod folder_lock;
mod format_upgrade;
mod fulltext;
mod import;
mod index_check;
mod index_list;
mod joins;
mod kept_limits;
mod large_reads;
mod late_reads;
mod lemma;
mod limits;
mod nesting_stack;
mod outline;
mod output;
mod parsed_memory;
mod path_index;
mod permissions;
mod range_index;
mod resources;
mod runaway_keys;
mod sandbox_expath_file;
mod sandbox_expath_write;
mod sandbox_files;
mod sandbox_hosts;
mod sandbox_openings;
mod schema_import;
mod slice1;
mod stored_modules;
mod timezone;
mod transactions;
mod transform;
mod transform_stream;
mod unavailable;
mod update;
mod validation;
mod validation_languages;
mod variables;

/// The real path of `path`, as a user would type it. Following links
/// matters on macOS, whose temporary folder `/var/...` is `/private/var/...`;
/// on Windows `canonicalize` also adds the `\\?\` prefix, which nobody types
/// and which is not a drive path in a `file:` URI, so it is taken off again.
pub fn real_path(path: &std::path::Path) -> std::path::PathBuf {
    let real = path.canonicalize().unwrap();
    let text = real.to_string_lossy().into_owned();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}").into();
    }
    match text.strip_prefix(r"\\?\") {
        Some(plain) => plain.into(),
        None => real,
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
