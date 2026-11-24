//! FT-07: `ft:search` with `lemma: true()` finds every form of a word,
//! from an index that files words under their lemmas, or directly in text
//! whose language is Czech or Latin, by `xml:lang` or option `language`.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, FullTextSpec, QueryRequest, ScramCredential, Session,
    StoreMode,
};

const PASSWORD: &str = "a long enough password";

fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../../testdata/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(path).unwrap()
}

/// Database `db` with the Haller dictionary in collections `lemmas`
/// (a Czech index on `//example`, `//lemma` and `//variant` with lemmas) and `plain`
/// (the same index without), and the sermon in collection `sermon`.
fn setup() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
    let engine = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = engine.session("admin");
    a.create_database("db").unwrap();
    for (coll, lemmas) in [("lemmas", true), ("plain", false)] {
        a.create_collection("db", coll).unwrap();
        a.store_document(
            "db",
            &format!("{coll}/haller.xml"),
            StoreMode::Create,
            fixture("haller1_0001-0017.xml"),
        )
        .unwrap();
        let spec = FullTextSpec {
            units: vec!["//example".into(), "//lemma".into(), "//variant".into()],
            language: "cs".into(),
            lemmas,
            ..FullTextSpec::default()
        };
        a.create_fulltext_index("db", coll, "text", spec.to_def().unwrap())
            .unwrap();
    }
    a.create_collection("db", "sermon").unwrap();
    a.store_document(
        "db",
        "sermon/sermo.xml",
        StoreMode::Create,
        fixture("Sermo_de_die_iudicii.xml"),
    )
    .unwrap();
    (dir, engine)
}

fn request(query: &str) -> QueryRequest {
    QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    }
}

fn run(s: &Session, query: &str) -> Vec<String> {
    s.execute(&request(query), &CancelToken::new())
        .unwrap()
        .map(|i| String::from_utf8(i.unwrap().data).unwrap())
        .collect()
}

fn explain(s: &Session, query: &str) -> String {
    s.explain(&request(query)).unwrap()
}

/// The lower-case words of the hits of `search` over `nodes`, sorted and
/// without repeats.
fn words(s: &Session, nodes: &str, search: &str) -> Vec<String> {
    run(
        s,
        &format!(
            "distinct-values(ft:search({nodes}, {search}) ! tokenize(lower-case(.), '\\W+')) \
             => sort()"
        ),
    )
}

fn units(coll: &str) -> String {
    format!(
        "collection('db/{coll}')//example | collection('db/{coll}')//lemma \
         | collection('db/{coll}')//variant"
    )
}

#[test]
fn nebe_finds_nebesa_and_nebi_through_the_index() {
    let (_dir, engine) = setup();
    let a = engine.session("admin");
    let by_lemma = "'nebe', map { 'lemma': true() }";
    let plan = explain(&a, &format!("ft:search({}, {by_lemma})", units("lemmas")));
    assert!(plan.contains("FullTextScan"), "{plan}");
    let found = words(&a, &units("lemmas"), by_lemma);
    for w in ["nebe", "nebesa", "nebi", "nebem", "nebes"] {
        assert!(found.contains(&w.to_owned()), "{w}: {found:?}");
    }
    // Without the option only the word itself is found.
    let exact = run(
        &a,
        &format!("count(ft:search({}, 'nebe'))", units("lemmas")),
    );
    let all = run(
        &a,
        &format!("count(ft:search({}, {by_lemma}))", units("lemmas")),
    );
    let (exact, all): (u32, u32) = (exact[0].parse().unwrap(), all[0].parse().unwrap());
    assert!(exact > 0 && all > exact, "{exact} {all}");
    // Every unit with one of the forms is a hit.
    let forms = run(
        &a,
        &format!(
            "count(ft:search({}, 'nebe OR nebesa OR nebi OR nebem OR nebes'))",
            units("lemmas")
        ),
    );
    assert!(all >= forms[0].parse::<u32>().unwrap());
    // A phrase by lemma: `nebe a země` finds `nebi a zemi` forms as well.
    assert!(
        !run(
            &a,
            &format!(
                "ft:search({}, '\"nebe a země\"', map {{ 'lemma': true() }})",
                units("lemmas")
            )
        )
        .is_empty()
    );
}

#[test]
fn an_index_without_lemmas_leaves_lemma_searches_to_a_direct_search() {
    let (_dir, engine) = setup();
    let a = engine.session("admin");
    let q = format!(
        "ft:search({}, 'nebe', map {{ 'lemma': true() }})",
        units("plain")
    );
    let plan = explain(&a, &q);
    assert!(!plan.contains("FullTextScan"), "{plan}");
    // The same index answers a search without the option.
    let plan = explain(&a, &format!("ft:search({}, 'nebe')", units("plain")));
    assert!(plan.contains("FullTextScan"), "{plan}");
    // Searched directly, the dictionary has no `xml:lang`, so only the
    // word itself is found.
    let found = words(&a, &units("plain"), "'nebe', map { 'lemma': true() }");
    assert!(!found.contains(&"nebi".to_owned()), "{found:?}");
    assert!(!run(&a, &q).is_empty());
}

#[test]
fn direct_searches_find_lemmas_in_text_with_a_language() {
    let (_dir, engine) = setup();
    let a = engine.session("admin");
    // The sermon's translation is `xml:lang="cze"`, its original `lat`.
    let p = "collection('db/sermon')//*:p";
    let cs = words(&a, p, "'nebe', map { 'lemma': true() }");
    assert!(cs.contains(&"nebesa".to_owned()), "{cs:?}");
    assert!(!words(&a, p, "'nebe'").contains(&"nebesa".to_owned()));
    // Latin words are in the medieval search form, so `caelum` finds
    // `celi` and `celo`.
    let la = words(&a, p, "'caelum', map { 'lemma': true() }");
    for w in ["celum", "celi", "celo"] {
        assert!(la.contains(&w.to_owned()), "{w}: {la:?}");
    }
}

#[test]
fn the_language_option_picks_an_index_of_that_language() {
    let (_dir, engine) = setup();
    let a = engine.session("admin");
    for q in [
        "nebe",
        "\"nebe a země\"",
        "nebe NEAR/3 hvězda",
        "neb*",
        "hvezda~",
    ] {
        let options = "map { 'lemma': true(), 'language': 'cs' }";
        let search = |nodes: &str| {
            format!(
                "ft:search({nodes}, '{}', {options}) ! (string(.) || ' ' || ft:score(.))",
                q.replace('\'', "''")
            )
        };
        let indexed = run(&a, &search(&units("lemmas")));
        assert!(explain(&a, &search(&units("lemmas"))).contains("FullTextScan"));
        // Searched directly in Czech, the same nodes give the same hits
        // and scores.
        let direct = run(
            &a,
            &format!(
                "let $units := ({})[true()] return {}",
                units("lemmas"),
                search("$units")
            ),
        );
        assert_eq!(indexed, direct, "{q}");
    }
    // An index of another language leaves the search to run directly.
    let latin = format!(
        "ft:search({}, 'nebe', map {{ 'lemma': true(), 'language': 'la' }})",
        units("lemmas")
    );
    assert!(!explain(&a, &latin).contains("FullTextScan"));
    // Without lemmas in the index, option `language` still finds the
    // forms, searched directly.
    let found = words(
        &a,
        &units("plain"),
        "'nebe', map { 'lemma': true(), 'language': 'cs' }",
    );
    assert!(found.contains(&"nebi".to_owned()), "{found:?}");
    // A language the plan cannot see searches directly.
    let q = format!(
        "let $l := 'c' || 's' return ft:search({}, 'nebe', map {{ 'lemma': true(), 'language': $l }})",
        units("lemmas")
    );
    assert!(!explain(&a, &q).contains("FullTextScan"));
    assert!(!run(&a, &q).is_empty());
}
