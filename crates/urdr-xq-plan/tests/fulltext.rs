//! The full-text hook (FT-03): which calls of `ft:search` an index can
//! answer, and the `EXPLAIN` output for them.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_xq_analyze::{NoModules, StaticContext, analyze_query};
use urdr_xq_plan::{
    Op, explain, fulltext_candidates, fulltext_scans, index_scans, lower, use_fulltext_indexes,
    use_path_index,
};
use urdr_xq_syntax::{Language, Version};

fn plan(q: &str) -> Op {
    let ctx = StaticContext::new(Language::XQuery, Version::V3_1);
    let module = analyze_query(q, &ctx, &NoModules).unwrap();
    use_path_index(lower(&module).unwrap())
}

/// Each candidate's paths and limit.
fn candidates(q: &str) -> Vec<String> {
    fulltext_candidates(&plan(q))
        .iter()
        .map(|c| {
            let paths: Vec<String> = c.paths.iter().map(|p| p.text()).collect();
            format!("{} {:?}", paths.join(" | "), c.limit)
        })
        .collect()
}

#[test]
fn searches_of_scanned_paths_with_host_values_are_candidates() {
    assert_eq!(
        candidates("ft:search(collection('db/c')//example, 'nebe')"),
        ["//example None"]
    );
    assert_eq!(
        candidates(
            "ft:search(collection('db/c')//lemma | collection('db/c')//example, 'nebe', \
             map { 'limit': 20 })"
        ),
        ["//lemma | //example Some(20)"]
    );
    assert_eq!(
        candidates(
            "declare variable $q external; ft:search(doc('db/c/a.xml')/dict/entry/lemma, $q)"
        ),
        ["/dict/entry/lemma None"]
    );
    // Paths and queries bound to variables first are seen through.
    assert_eq!(
        candidates("let $x := collection('db/c')//example return ft:search($x, 'nebe')"),
        ["//example None"]
    );
    assert_eq!(
        candidates(
            "let $c := collection('db/c') let $q := 'nebe' \
             return ft:search($c//lemma | $c//example, $q)"
        ),
        ["//lemma | //example None"]
    );
    // Not candidates: a computed query, a filtered path, two sources, no
    // source, a value key, a path bound once and searched in a loop.
    for q in [
        "ft:search(collection('db/c')//example, concat('ne', 'be'))",
        "ft:search(collection('db/c')//example[1], 'nebe')",
        "ft:search(collection('db/c')//lemma | collection('db/d')//lemma, 'nebe')",
        "ft:search(//example, 'nebe')",
        "ft:search(collection('db/c')//entry[@id = 'x'], 'nebe')",
        "let $x := collection('db/c')//example for $q in ('a', 'b') return ft:search($x, $q)",
    ] {
        assert!(candidates(q).is_empty(), "{q}");
    }
}

#[test]
fn chosen_searches_become_full_text_scans() {
    let q = "ft:search(collection('db/c')//example, 'nebe'), \
             ft:search(collection('db/c')//lemma, 'pes', map { 'limit': 3 })";
    let mut seen = Vec::new();
    let p = use_fulltext_indexes(plan(q), &mut |c| {
        seen.push(c.paths[0].text());
        (c.paths[0].text() == "//lemma").then(|| "text".to_owned())
    });
    assert_eq!(seen, ["//example", "//lemma"]);
    let scans = fulltext_scans(&p);
    assert_eq!(scans.len(), 1);
    assert_eq!(
        (scans[0].id, scans[0].index, scans[0].limit),
        (0, "text", Some(3))
    );
    let text = explain(&p);
    assert!(
        text.contains("FullTextScan #0 fulltext-index text //lemma"),
        "{text}"
    );
    assert!(text.contains("Limit 3"), "{text}");
    assert!(text.contains("Call ft:search#2"), "{text}");
    // The scanned paths are the host's: the path scans inside the full-text
    // scan are not listed for it, those of the other search are.
    let listed: Vec<String> = index_scans(&p).iter().map(|s| s.path.text()).collect();
    assert_eq!(listed, ["//example"]);
}
