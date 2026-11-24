//! Listing indexes (decision `list-indexes`): each readable collection
//! with its value index state and its full-text indexes as specs.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, CollectionIndexes, Engine, FullTextSpec, Grant, KeyField, KeyType,
    Privilege, QueryRequest, RangeIndexInfo, ScramCredential, StoreMode,
};

fn spec(units: &[&str]) -> FullTextSpec {
    FullTextSpec {
        units: units.iter().map(|u| (*u).to_owned()).collect(),
        inline: vec!["seg".into()],
        replace_inline: false,
        skip: vec!["note".into()],
        language: "cs".into(),
        no_latin_rules: false,
        lemmas: false,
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
        range: Vec::new(),
    };
    let with_text = CollectionIndexes {
        collection: "a".into(),
        value_index: true,
        value_index_deferred: false,
        full_text: vec![("entries".into(), entries), ("senses".into(), senses)],
        range: Vec::new(),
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

/// Range indexes are listed with a target that declares the same index
/// again (decision `index-admin`).
#[test]
fn range_indexes_are_listed_with_their_definitions() {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let e = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = e.session("admin");
    a.create_database("d").unwrap();
    a.create_collection("d", "c").unwrap();
    let fields = vec![
        KeyField {
            expr: "@date".into(),
            ty: KeyType::Date,
        },
        KeyField {
            expr: "form/orth".into(),
            ty: KeyType::String {
                collation: Some("http://www.w3.org/2013/collation/UCA?lang=cs".into()),
            },
        },
    ];
    let targets = [
        ("dates", "//entry", "//entry"),
        (
            "tei",
            "/Q{http://www.tei-c.org/ns/1.0}TEI//*:date",
            "/Q{http://www.tei-c.org/ns/1.0}TEI//*:date",
        ),
        ("ns", "//Q{urn:x}*", "//Q{urn:x}*"),
        ("all", "//*", "//*"),
    ];
    for (name, target, _) in targets {
        a.create_index("d", "c", name, target, fields.clone())
            .unwrap();
    }
    let listed = a.indexes("d", "c").unwrap().remove(0).range;
    let mut want: Vec<RangeIndexInfo> = targets
        .iter()
        .map(|(name, _, text)| RangeIndexInfo {
            name: (*name).into(),
            target: (*text).into(),
            fields: fields.clone(),
        })
        .collect();
    want.sort_by(|x, y| x.name.cmp(&y.name));
    assert_eq!(listed, want);

    // Each listed target declares the same index again.
    a.create_collection("d", "copy").unwrap();
    for i in &listed {
        a.create_index("d", "copy", &i.name, &i.target, i.fields.clone())
            .unwrap();
    }
    assert_eq!(a.indexes("d", "copy").unwrap().remove(0).range, listed);

    a.drop_index("d", "c", "dates").unwrap();
    assert_eq!(a.indexes("d", "c").unwrap().remove(0).range.len(), 3);
}

/// The value index switch (decision `index-admin`) needs `manage` on the
/// collection; turning it on builds at once for a database manager, and
/// leaves the build to the database for a collection manager.
#[test]
fn the_value_index_can_be_switched_after_creation() {
    let dir = tempfile::tempdir().unwrap();
    let admin = ScramCredential::new("admin password", 4096).unwrap();
    let e = Engine::open(dir.path(), Arc::new(AccessControl::in_memory(admin))).unwrap();
    let a = e.session("admin");
    a.create_database("d").unwrap();
    a.create_collection("d", "c").unwrap();
    a.store_document(
        "d",
        "c/1.xml",
        StoreMode::Create,
        b"<r><k>x</k></r>".to_vec(),
    )
    .unwrap();
    let state = |s: &urdr_engine::Session| {
        let c = s.indexes("d", "c").unwrap().remove(0);
        (c.value_index, c.value_index_deferred)
    };
    let hits = |s: &urdr_engine::Session| {
        let request = QueryRequest {
            query: "count(collection('d/c')//k[. = 'x'])".into(),
            ..QueryRequest::default()
        };
        s.execute(&request, &CancelToken::new())
            .unwrap()
            .map(|i| String::from_utf8(i.unwrap().data).unwrap())
            .collect::<String>()
    };

    assert!(a.set_value_index("d", "c", false).unwrap());
    assert!(!a.set_value_index("d", "c", false).unwrap());
    assert_eq!(state(&a), (false, false));
    assert_eq!(hits(&a), "1");
    // An admin's switch builds at once.
    assert!(a.set_value_index("d", "/c/", true).unwrap());
    assert_eq!(state(&a), (true, false));
    assert_eq!(hits(&a), "1");

    a.create_user("m", "user password").unwrap();
    a.create_user("w", "user password").unwrap();
    for (user, privilege) in [("m", Privilege::Manage), ("w", Privilege::Write)] {
        a.grant_user(
            user,
            Grant::Collection {
                database: "d".into(),
                collection: "c".into(),
                privilege,
            },
        )
        .unwrap();
    }
    let (m, w) = (e.session("m"), e.session("w"));
    let code = |r: Result<bool, urdr_engine::EngineError>| r.unwrap_err().code.to_string();
    assert_eq!(code(w.set_value_index("d", "c", false)), "urdr:PERM0001");
    assert_eq!(
        code(w.set_collection_settings("d", "c", None)),
        "urdr:PERM0001"
    );
    assert_eq!(
        code(a.set_collection_settings("d", "none", None)),
        "urdr:RES0001"
    );
    assert!(!a.set_collection_settings("d", "c", None).unwrap());
    assert_eq!(code(m.set_value_index("d", "none", false)), "urdr:PERM0001");
    assert_eq!(code(a.set_value_index("d", "none", false)), "urdr:RES0001");
    assert!(m.set_value_index("d", "c", false).unwrap());
    // A collection manager's switch waits for the database's own build.
    assert!(m.set_value_index("d", "c", true).unwrap());
    assert_eq!(state(&m), (true, true));
    assert_eq!(hits(&m), "1");
    a.build_value_indexes("d", "c").unwrap();
    assert_eq!(state(&m), (true, false));
}
