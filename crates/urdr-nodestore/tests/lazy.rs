//! A document read from the store keeps its records as the bytes they
//! are stored as and reads them when asked (decision `lazy-records`). It
//! must answer everything as the document built from its records does:
//! the one storing it returns.
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;

use proptest::prelude::*;
use urdr_bufmgr::BufferConfig;
use urdr_nodestore::record::Body;
use urdr_nodestore::{NodeStore, StoredDocument};
use urdr_sim::Sim;
use urdr_txn::{Database, DbConfig};
use urdr_wal::WalConfig;
use urdr_xdm::{NodeKey, TreeSource};

const DIR: &str = "/db";
const ID: [u8; 16] = *b"nodestore-lazy!!";

fn config() -> DbConfig {
    DbConfig {
        buffer: BufferConfig {
            capacity: 256,
            max_pages: 1 << 16,
        },
        wal: WalConfig {
            segment_size: 4 * 1024 * 1024,
        },
    }
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/fixtures")
            .join(name),
    )
    .unwrap()
}

/// Text that does not compress, so its chunks are stored as they are.
fn noise(len: usize) -> String {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut text = String::new();
    for _ in 0..len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        text.push(char::from_u32(0x4E00 + (x % 20_000) as u32).unwrap());
    }
    text
}

/// Everything a document answers, for every node, is what `built`
/// answers.
fn same(built: &StoredDocument, read: &StoredDocument) {
    assert_eq!(read.node_count(), built.node_count());
    assert_eq!(read.doc_id(), built.doc_id());
    assert_eq!(read.is_partial(), built.is_partial());
    assert_eq!(read.root(), built.root());
    for n in (0..built.node_count() as u64 + 1).map(NodeKey) {
        assert_eq!(read.kind(n), built.kind(n), "{n:?}");
        assert_eq!(read.name(n), built.name(n), "{n:?}");
        assert_eq!(read.parent(n), built.parent(n), "{n:?}");
        assert_eq!(read.first_child(n), built.first_child(n), "{n:?}");
        assert_eq!(read.next_sibling(n), built.next_sibling(n), "{n:?}");
        assert_eq!(read.first_attribute(n), built.first_attribute(n), "{n:?}");
        assert_eq!(read.next_attribute(n), built.next_attribute(n), "{n:?}");
        assert_eq!(read.string_value(n), built.string_value(n), "{n:?}");
        assert_eq!(
            read.in_scope_namespaces(n),
            built.in_scope_namespaces(n),
            "{n:?}"
        );
        assert_eq!(read.label(n), built.label(n), "{n:?}");
        if let Some(label) = built.label(n) {
            assert_eq!(read.find(label), Some(n));
        }
    }
    // Written from the bytes, before the records are built from them.
    assert_eq!(read.to_xml(), built.to_xml());
    assert_eq!(read.records(), built.records());
    assert_eq!(read.events(), built.events());
    for r in built.records() {
        if let Body::Element { name, .. } | Body::Attribute { name, .. } = &r.body {
            assert_eq!(read.name_by_id(*name), built.name_by_id(*name));
            assert!(read.name_by_id(*name).is_some());
        }
    }
}

/// Stores `docs` and compares each, read back in every way, with the
/// document storing it gave.
fn check(seed: u64, docs: &[Vec<u8>]) {
    let sim = Sim::new(seed);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new(DIR), ID, config())
                .await
                .unwrap();
            let store = NodeStore::open(&db).await.unwrap();
            let txn = db.begin().await.unwrap();
            let mut built = Vec::new();
            for (i, xml) in docs.iter().enumerate() {
                let (_, doc) = store.store_xml_doc(&txn, i as u64 + 1, xml).await.unwrap();
                built.push(doc);
            }
            txn.commit().await.unwrap();
            let snap = db.snapshot();
            let names = store.name_table().await.unwrap();
            for (i, built) in built.iter().enumerate() {
                let id = i as u64 + 1;
                let read = store.read(&snap, id).await.unwrap().unwrap();
                same(built, &read);
                let encoded = store.read_encoded(&snap, id).await.unwrap().unwrap();
                // The records built without a tree are the same ones.
                assert_eq!(encoded.clone().into_records().unwrap(), built.records());
                same(built, &encoded.decode(&names).unwrap());
                // Every node as a target: the whole document, read as a
                // partial one.
                let all: Vec<_> = (0..built.node_count() as u64)
                    .filter_map(|n| built.label(NodeKey(n)).cloned())
                    .collect();
                let part = store
                    .read_partial(&snap, id, &all[..1])
                    .await
                    .unwrap()
                    .unwrap();
                assert!(part.is_partial());
                assert_eq!(part.records(), built.records());
                assert_eq!(part.to_xml(), built.to_xml());
            }
        })
        .unwrap();
}

#[test]
fn a_document_read_answers_as_the_one_built_from_its_records() {
    // Entity references whose expansions hold elements, in every element,
    // with attribute lists long enough to be cut by chunks.
    let mut entities = String::from(
        "<?xml version=\"1.0\"?>\n<!DOCTYPE r [<!ENTITY e \"ent\">\n\
         <!ENTITY sig '<b q=\"1\">ok<i/></b>'>]>\n<r a=\"1\" b=\"2\">",
    );
    for i in 0..300 {
        entities.push_str(&format!("<s n=\"{i}\""));
        for j in 0..(i % 7) {
            entities.push_str(&format!(" a{j}=\"{}\"", "v".repeat(40 * j)));
        }
        entities.push_str(&format!(
            ">t{i} &e; <w>x&e;</w>&sig;<e/><e></e> ]]&gt; a>b</s>\n"
        ));
    }
    entities.push_str("</r>\n<!-- after -->\n");
    // More names than the first table of names a document's nodes use
    // has room for, each used twice.
    let mut names = String::from("<r>");
    for i in 0..700 {
        names.push_str(&format!("<n{i} a{i}=\"{i}\"/><n{i}>t</n{i}>"));
    }
    names.push_str("</r>");
    check(
        17,
        &[
            // Many compressed chunks.
            fixture("haller1_0001-0017.xml"),
            fixture("Sermo_de_die_iudicii.xml"),
            entities.into_bytes(),
            names.into_bytes(),
            // Chunks stored as they are, with namespaces and attributes.
            format!(
                r#"<r xmlns="urn:a" xmlns:b="urn:b" b:x="1"><b:t y="2">{}</b:t><!--c--><?p q?></r>"#,
                noise(30_000)
            )
            .into_bytes(),
            // Declaration, doctype, entities, CDATA, namespaces declared
            // and undeclared, attributes with references, a defaulted
            // attribute, comments and PIs inside and outside the root.
            br#"<?xml version="1.0" encoding="UTF-8" standalone="no"?>
<!DOCTYPE r PUBLIC "-//a//b" "r.dtd" [<!ENTITY e "ent"><!ATTLIST r lang CDATA "la">]>
<!--before--><?p before?>
<r xmlns="urn:a" xmlns:b="urn:b&amp;c" b:x="a&amp;b" y='&e;' q='"&#9;&#10;&lt;'>t&e;<![CDATA[<c>]]>]]&gt;<b:s/><!--c--><?q d?>
  <s xmlns="" xml:lang="cs">x&#13;<t xmlns:b="urn:other">&#233;&#x20AC;</t></s>&undeclared;</r>
<!--after--><?p?>"#
                .to_vec(),
            b"<e/>".to_vec(),
            b"<e></e>".to_vec(),
        ],
    );
}

/// An element with some attributes, namespace declarations and children.
fn element() -> impl Strategy<Value = String> {
    let name = prop_oneof![Just("a"), Just("b"), Just("p:c"), Just("d")];
    let text = || proptest::string::string_regex("[a-c é€]{0,6}").unwrap();
    let leaf = prop_oneof![
        text(),
        text().prop_map(|t| format!("<!--{t}-->")),
        text().prop_map(|t| format!("<?pi {t}?>")),
        text().prop_map(|t| format!("<![CDATA[{t}]]>")),
        Just("&amp;&#233;".to_owned()),
        Just("<e/>".to_owned()),
    ];
    leaf.prop_recursive(5, 48, 6, move |inner| {
        (
            name.clone(),
            proptest::collection::btree_map(
                prop_oneof![Just("x"), Just("y"), Just("p:z"), Just("xml:id")],
                text(),
                0..3,
            ),
            proptest::option::of(prop_oneof![Just("urn:u"), Just("")]),
            proptest::collection::vec(inner, 0..6),
        )
            .prop_map(|(name, attributes, default_ns, children)| {
                let mut out = format!("<{name}");
                if let Some(ns) = default_ns {
                    out.push_str(&format!(" xmlns=\"{ns}\""));
                }
                for (a, v) in attributes {
                    out.push_str(&format!(" {a}=\"{v}\""));
                }
                out.push('>');
                out.extend(children);
                out.push_str(&format!("</{name}>"));
                out
            })
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn any_document_read_answers_as_the_one_built(
        before in prop_oneof![Just(""), Just("<?xml version=\"1.0\"?>\n<!--b-->")],
        content in proptest::collection::vec(element(), 0..5),
        after in prop_oneof![Just(""), Just("\n<?after?>\n")],
    ) {
        let xml = format!(
            "{before}<r xmlns:p=\"urn:p\">{}</r>{after}",
            content.concat()
        );
        check(23, &[xml.into_bytes()]);
    }
}
