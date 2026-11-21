//! Listing indexes (decision `list-indexes`): each readable collection
//! with its value index state and its full-text indexes as specs.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CollectionIndexes, Engine, FullTextSpec, Grant, Privilege, ScramCredential,
};

fn spec(units: &[&str]) -> FullTextSpec {
    FullTextSpec {
        units: units.iter().map(|u| (*u).to_owned()).collect(),
        inline: vec!["seg".into()],
        replace_inline: false,
        skip: vec!["note".into()],
        language: "cs".into(),
        no_latin_rules: false,
    }
}

#[test]
fn collections_list_their_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let e = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = e.session("admin");
    a.create_database("d").unwrap();
    for c in ["a", "a/sub", "b"] {
        a.create_collection("d", c).unwrap();
    }
    let entries = spec(&["//entry"]);
    let senses = spec(&["//sense/example", "//lemma"]);
    a.create_fulltext_index("d", "a", "entries", entries.to_def().unwrap())
        .unwrap();
    a.create_fulltext_index("d", "a", "senses", senses.to_def().unwrap())
        .unwrap();
    assert!(a.defer_value_index("d", "b").unwrap());

    let plain = |name: &str, deferred: bool| CollectionIndexes {
        collection: name.into(),
        value_index: true,
        value_index_deferred: deferred,
        full_text: Vec::new(),
    };
    let with_text = CollectionIndexes {
        collection: "a".into(),
        value_index: true,
        value_index_deferred: false,
        full_text: vec![("entries".into(), entries), ("senses".into(), senses)],
    };
    assert_eq!(
        a.indexes("d", "").unwrap(),
        [with_text.clone(), plain("a/sub", false), plain("b", true)]
    );
    assert_eq!(a.indexes("d", "/a/").unwrap(), [with_text]);

    // Building the deferred index shows at once.
    a.build_value_indexes("d", "b").unwrap();
    assert_eq!(a.indexes("d", "b").unwrap(), [plain("b", false)]);

    let code = |r: Result<Vec<CollectionIndexes>, urdr_engine::EngineError>| {
        r.unwrap_err().code.to_string()
    };
    assert_eq!(code(a.indexes("d", "none")), "urdr:RES0001");
    assert_eq!(code(a.indexes("none", "")), "urdr:RES0001");

    // A reader of one collection sees that one only, and nothing of the
    // others or of a database they cannot read.
    a.create_user("u", "user password").unwrap();
    a.grant_user(
        "u",
        Grant::Collection {
            database: "d".into(),
            collection: "b".into(),
            privilege: Privilege::Read,
        },
    )
    .unwrap();
    let u = e.session("u");
    assert_eq!(u.indexes("d", "").unwrap(), [plain("b", false)]);
    assert_eq!(code(u.indexes("d", "a")), "urdr:PERM0001");
    a.create_database("other").unwrap();
    assert_eq!(code(u.indexes("other", "")), "urdr:PERM0001");
    assert_eq!(code(u.indexes("none", "")), "urdr:PERM0001");
}
