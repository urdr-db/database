//! Studio's list of built-in functions for completion in query tabs
//! (`clients/studio/src/editor/functions.json`) is made from
//! [`FUNCTIONS`], so that Studio never suggests a function the server
//! lacks or misses one it has. This test fails when the two differ;
//! rewrite the file with `URDR_BLESS=1 cargo test -p urdr-xq-functions
//! --test studio_catalog`.

use std::fmt::Write as _;
use std::path::Path;

use urdr_xq_functions::signatures::FUNCTIONS;
use urdr_xq_syntax::Version;

fn version(v: Version) -> &'static str {
    match v {
        Version::V1_0 => "1.0",
        Version::V3_0 => "3.0",
        Version::V3_1 => "3.1",
        _ => "4.0",
    }
}

/// The catalog as Studio reads it: one line per function, sorted as the
/// table is.
fn catalog() -> String {
    let mut out = String::from("[\n");
    for (i, f) in FUNCTIONS.iter().enumerate() {
        let arities = f
            .arities_in(Version::V4_0)
            .iter()
            // A variadic function lists only its counts below the open end.
            .filter(|&&n| f.variadic_from().is_none_or(|min| n < min))
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let _ = write!(
            out,
            "  {{\"prefix\":\"{}\",\"name\":\"{}\",\"arities\":[{arities}],\"since\":\"{}\"",
            f.namespace.prefix(),
            f.local,
            version(f.since),
        );
        if let Some(n) = f.variadic_from() {
            let _ = write!(out, ",\"variadicFrom\":{n}");
        }
        out.push('}');
        if i + 1 < FUNCTIONS.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("]\n");
    out
}

#[test]
fn studio_catalog_matches_the_table() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../clients/studio/src/editor/functions.json");
    let got = catalog();
    if std::env::var_os("URDR_BLESS").is_some() {
        std::fs::write(&path, &got).expect("write Studio's function list");
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        got == want,
        "Studio's function list is out of date; see the module docs"
    );
}
