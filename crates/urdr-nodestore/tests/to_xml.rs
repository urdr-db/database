//! `StoredDocument::to_xml` writes a stored document from its records as
//! they are, and gives byte for byte what `write_events` makes of the
//! document's events (invariant 21).
#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use std::path::Path;

use urdr_bufmgr::BufferConfig;
use urdr_nodestore::NodeStore;
use urdr_sim::Sim;
use urdr_txn::{Database, DbConfig};
use urdr_wal::WalConfig;
use urdr_xml_parse::{ParseOptions, parse_to_events};
use urdr_xml_serialize::write_events;

const DIR: &str = "/db";
const ID: [u8; 16] = *b"nodestore-to-xml";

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

fn documents() -> Vec<Vec<u8>> {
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
    vec![
        fixture("haller1_0001-0017.xml"),
        fixture("Sermo_de_die_iudicii.xml"),
        entities.into_bytes(),
        // Declaration, doctype, entities, CDATA, namespaces, attributes
        // with references and with characters to escape, a defaulted
        // attribute, comments and PIs inside and outside the root.
        br#"<?xml version="1.0" encoding="UTF-8" standalone="no"?>
<!DOCTYPE r PUBLIC "-//a//b" "r.dtd" [<!ENTITY e "ent"><!ATTLIST r lang CDATA "la">]>
<!--before--><?p before?>
<r xmlns="urn:a" xmlns:b="urn:b&amp;c" b:x="a&amp;b" y='&e;' q='"&#9;&#10;&lt;'>t&e;<![CDATA[<c>]]>]]&gt;<b:s/><!--c--><?q d?>
  <s>x&#13;</s>&undeclared;</r>
<!--after--><?p?>"#
            .to_vec(),
        b"<e/>".to_vec(),
        b"<e></e>".to_vec(),
    ]
}

#[test]
fn a_document_is_written_as_its_events_are() {
    let sim = Sim::new(11);
    let fs = sim.fs();
    sim.handle()
        .block_on(async {
            let db = Database::create(&fs, Path::new(DIR), ID, config())
                .await
                .unwrap();
            let store = NodeStore::open(&db).await.unwrap();
            let txn = db.begin().await.unwrap();
            let docs = documents();
            for (i, xml) in docs.iter().enumerate() {
                let (_, stored) = store.store_xml_doc(&txn, i as u64 + 1, xml).await.unwrap();
                // As stored, before it is read back.
                assert_eq!(
                    stored.to_xml(),
                    write_events(&stored.events()),
                    "document {i}"
                );
            }
            txn.commit().await.unwrap();
            let snap = db.snapshot();
            for (i, xml) in docs.iter().enumerate() {
                let read = store.read(&snap, i as u64 + 1).await.unwrap().unwrap();
                let events = parse_to_events(xml, ParseOptions::default()).unwrap();
                assert_eq!(read.events(), events, "document {i}");
                assert_eq!(read.to_xml(), write_events(&events), "document {i}");
            }
        })
        .unwrap();
}
